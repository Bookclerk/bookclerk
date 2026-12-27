//! One WebRTC connection: a UDP socket, an ICE agent and the byte ranges
//! being sent on its data channels.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use serde_json::json;
use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;

use crate::App;

/// Largest message sent on a channel.
const CHUNK: usize = 16 * 1024;
/// Stop writing to a channel while more than this is waiting.
const HIGH_WATER: usize = 256 * 1024;
/// Most ranges in flight on one connection.
const MAX_SENDS: usize = 16;

/// What the page asks for in a channel's first message.
#[derive(Deserialize)]
struct Ask {
    /// The book's id.
    book: String,
    /// First byte.
    start: u64,
    /// Last byte, included.
    end: u64,
}

/// A range being sent.
struct Send {
    /// The bytes.
    body: Vec<u8>,
    /// How many were written.
    at: usize,
}

/// The request part of a STUN message: its cookie and transaction id.
const STUN_ID: [u8; 16] = *b"\x21\x12\xa4\x42bookclerktst";

/// The address this computer uses to reach the internet, for one IP version.
fn local_ip(v6: bool) -> Result<IpAddr> {
    // Connecting a UDP socket sends nothing; it only picks a route.
    let probe = if v6 {
        let probe = std::net::UdpSocket::bind("[::]:0")?;
        probe.connect("[2606:4700::1]:9")?;
        probe
    } else {
        let probe = std::net::UdpSocket::bind("0.0.0.0:0")?;
        probe.connect("192.0.2.1:9")?;
        probe
    };
    Ok(probe.local_addr()?.ip())
}

/// Asks a STUN server which address our packets come from.
async fn outside_address(socket: &UdpSocket, server: &str) -> Result<SocketAddr> {
    let v6 = socket.local_addr()?.is_ipv6();
    let server = tokio::net::lookup_host(server)
        .await?
        .find(|a| a.is_ipv6() == v6)
        .context("the STUN server has no address of this IP version")?;
    let mut ask = vec![0x00, 0x01, 0x00, 0x00];
    ask.extend_from_slice(&STUN_ID);
    let mut buf = [0u8; 512];
    for _ in 0..3 {
        socket.send_to(&ask, server).await?;
        let wait = tokio::time::timeout(Duration::from_millis(500), socket.recv_from(&mut buf));
        let Ok(Ok((n, from))) = wait.await else {
            continue;
        };
        if from == server && buf[4..20] == STUN_ID {
            return parse_mapped(&buf[..n]).context("no XOR-MAPPED-ADDRESS");
        }
    }
    bail!("the STUN server did not answer")
}

/// Finds an `XOR-MAPPED-ADDRESS` in a STUN answer.
fn parse_mapped(msg: &[u8]) -> Option<SocketAddr> {
    let mut rest = msg.get(20..)?;
    loop {
        let kind = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?);
        let len = usize::from(u16::from_be_bytes(rest.get(2..4)?.try_into().ok()?));
        let value = rest.get(4..4 + len)?;
        if kind == 0x0020 && len >= 4 {
            let port = u16::from_be_bytes([value[2] ^ 0x21, value[3] ^ 0x12]);
            let mut ip: Vec<u8> = value[4..].to_vec();
            for (byte, key) in ip.iter_mut().zip(STUN_ID) {
                *byte ^= key;
            }
            let ip: IpAddr = match value[1] {
                1 => <[u8; 4]>::try_from(ip).ok()?.into(),
                2 => <[u8; 16]>::try_from(ip).ok()?.into(),
                _ => return None,
            };
            return Some((ip, port).into());
        }
        rest = rest.get(4 + len.next_multiple_of(4)..)?;
    }
}

/// Opens a socket for one IP version and offers its addresses.
async fn open(app: &App, rtc: &mut Rtc, v6: bool) -> Result<UdpSocket> {
    let socket = UdpSocket::bind((local_ip(v6)?, 0)).await?;
    let local = socket.local_addr()?;
    rtc.add_local_candidate(Candidate::host(local, "udp")?);
    if let Some(server) = &app.stun {
        match outside_address(&socket, server).await {
            Ok(outside) if outside != local => {
                rtc.add_local_candidate(Candidate::server_reflexive(outside, local, "udp")?);
            }
            Ok(_) => {}
            Err(e) => app.log("host", json!({ "stun_failed": e.to_string(), "v6": v6 })),
        }
    }
    Ok(socket)
}

/// Waits for a packet, or forever when there is no socket.
async fn receive(
    socket: Option<&UdpSocket>,
    buf: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    match socket {
        Some(socket) => socket.recv_from(buf).await,
        None => std::future::pending().await,
    }
}

/// Accepts an offer and starts serving the connection.
pub async fn accept(app: Arc<App>, body: &[u8]) -> Result<Vec<u8>> {
    let offer: SdpOffer = serde_json::from_slice(body)?;
    let mut rtc = RtcConfig::new().build(Instant::now());
    let v4 = open(&app, &mut rtc, false).await?;
    // Many homes have no IPv6, and the test goes on without it.
    let v6 = match open(&app, &mut rtc, true).await {
        Ok(socket) => Some(socket),
        Err(e) => {
            app.log("host", json!({ "no_ipv6": e.to_string() }));
            None
        }
    };
    let answer = rtc.sdp_api().accept_offer(offer)?;
    let answer = serde_json::to_vec(&answer)?;
    tokio::spawn(async move {
        let mut packets = [0u64; 2];
        let end = run(&app, rtc, v4, v6, &mut packets).await;
        app.log(
            "host",
            json!({
                "connection_ended": end.err().map(|e| e.to_string()),
                "packets_v4": packets[0],
                "packets_v6": packets[1],
            }),
        );
    });
    Ok(answer)
}

/// Drives one connection until it closes, counting the packets that arrive
/// over IPv4 and IPv6.
async fn run(
    app: &App,
    mut rtc: Rtc,
    v4: UdpSocket,
    v6: Option<UdpSocket>,
    packets: &mut [u64; 2],
) -> Result<()> {
    let (local4, local6) = (
        v4.local_addr()?,
        v6.as_ref().map(UdpSocket::local_addr).transpose()?,
    );
    let mut sends: HashMap<ChannelId, Send> = HashMap::new();
    let (mut buf4, mut buf6) = (vec![0u8; 2000], vec![0u8; 2000]);
    // The ICE agent has no clock until its first input. Without this it waits
    // for the other side's packet, which a home router blocks.
    rtc.handle_input(Input::Timeout(Instant::now()))?;
    loop {
        pump(&mut rtc, &mut sends)?;
        let deadline = loop {
            match rtc.poll_output()? {
                Output::Timeout(at) => break at,
                Output::Transmit(t) => {
                    // A lost packet is sent again, so a full socket is fine.
                    let socket = if t.destination.is_ipv6() {
                        v6.as_ref()
                    } else {
                        Some(&v4)
                    };
                    if let Some(socket) = socket {
                        let _ = socket.send_to(&t.contents, t.destination).await;
                    }
                }
                Output::Event(event) => {
                    if !on_event(app, &mut rtc, &mut sends, event)? {
                        return Ok(());
                    }
                }
            }
            pump(&mut rtc, &mut sends)?;
        };
        if !rtc.is_alive() {
            return Ok(());
        }
        tokio::select! {
                   got = receive(Some(&v4), &mut buf4) => {
                       let (n, source) = got?;
                       packets[0] += 1;
        take(&mut rtc, source, local4, &buf4[..n])?;
                   }
                   got = receive(v6.as_ref(), &mut buf6) => {
                       let (n, source) = got?;
                       if let Some(local) = local6 {
                           packets[1] += 1;
        take(&mut rtc, source, local, &buf6[..n])?;
                       }
                   }
                   () = tokio::time::sleep_until(deadline.into()) => {
                       rtc.handle_input(Input::Timeout(Instant::now()))?;
                   }
               }
    }
}

/// Hands one packet to the connection.
fn take(rtc: &mut Rtc, source: SocketAddr, destination: SocketAddr, packet: &[u8]) -> Result<()> {
    if let Ok(contents) = packet.try_into() {
        rtc.handle_input(Input::Receive(
            Instant::now(),
            Receive {
                proto: Protocol::Udp,
                source,
                destination,
                contents,
            },
        ))?;
    }
    Ok(())
}

/// Handles one event. Returns whether the connection goes on.
fn on_event(
    app: &App,
    rtc: &mut Rtc,
    sends: &mut HashMap<ChannelId, Send>,
    event: Event,
) -> Result<bool> {
    match event {
        Event::IceConnectionStateChange(state) => {
            app.log("host", json!({ "ice": format!("{state:?}") }));
            return Ok(state != IceConnectionState::Disconnected);
        }
        Event::ChannelOpen(id, _) => {
            if let Some(mut channel) = rtc.channel(id) {
                channel.set_buffered_amount_low_threshold(HIGH_WATER / 2);
            }
        }
        Event::ChannelData(data) => {
            let ask = serde_json::from_slice::<Ask>(&data.data).ok();
            let body = ask.and_then(|a| {
                app.log("host", json!({ "direct_range": [a.start, a.end] }));
                app.books.get(&a.book)?.read(a.start, a.end).ok()
            });
            match body {
                Some(body) if sends.len() < MAX_SENDS => {
                    sends.insert(data.id, Send { body, at: 0 });
                }
                _ => {
                    if let Some(mut channel) = rtc.channel(data.id) {
                        channel.write(false, b"refused")?;
                    }
                }
            }
        }
        Event::ChannelClose(id) => {
            sends.remove(&id);
        }
        _ => {}
    }
    Ok(true)
}

/// Writes as much of each range as its channel has room for.
fn pump(rtc: &mut Rtc, sends: &mut HashMap<ChannelId, Send>) -> Result<()> {
    let ids: Vec<ChannelId> = sends.keys().copied().collect();
    for id in ids {
        let Some(mut channel) = rtc.channel(id) else {
            sends.remove(&id);
            continue;
        };
        let Some(send) = sends.get_mut(&id) else {
            continue;
        };
        while send.at < send.body.len() && channel.buffered_amount() < HIGH_WATER {
            let end = (send.at + CHUNK).min(send.body.len());
            if !channel.write(true, &send.body[send.at..end])? {
                break;
            }
            send.at = end;
        }
        if send.at == send.body.len() {
            sends.remove(&id);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_mapped_address_and_refuses_short_messages() {
        let mut msg = vec![0u8; 20];
        msg.extend_from_slice(&[0x00, 0x20, 0, 8, 0, 1, 0x21 ^ 0x1f, 0x12 ^ 0x90]);
        msg.extend_from_slice(&[0x21 ^ 203, 0x12, 0xa4 ^ 113, 0x42 ^ 7]);
        assert_eq!(
            parse_mapped(&msg),
            Some("203.0.113.7:8080".parse().unwrap())
        );
        for n in 0..msg.len() {
            assert_eq!(parse_mapped(&msg[..n]), None);
        }
        let mut msg = vec![0u8; 20];
        msg.extend_from_slice(&[0x00, 0x20, 0, 20, 0, 2, 0x21 ^ 0x1f, 0x12 ^ 0x90]);
        let ip: std::net::Ipv6Addr = "2001:db8::7".parse().unwrap();
        msg.extend(ip.octets().iter().zip(STUN_ID).map(|(a, b)| a ^ b));
        assert_eq!(
            parse_mapped(&msg),
            Some("[2001:db8::7]:8080".parse().unwrap())
        );
    }
}
