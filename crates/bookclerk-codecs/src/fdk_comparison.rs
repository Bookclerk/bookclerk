//! Compares the Rust port of FDK AAC with Fraunhofer's C library, both ways.
//! The C library (`fdk-aac`) is only a test dependency.
//!
//! The port is of version 2.0.3 and the C crate holds an older one. AAC-LC is
//! the same to the bit in both; the HE-AAC profiles are close.

// Test code: a stream that does not encode or decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fdk_aac::{dec, enc};
use fdk_aac_rs::{decoder, encoder};

/// What one comparison encodes with.
#[derive(Debug, Clone, Copy)]
struct Setup {
    /// The AAC profile.
    profile: Profile,
    /// Sample rate in hertz.
    rate_hz: u32,
    /// Interleaved channels, 1 or 2.
    channels: u16,
    /// Constant bit rate in bits per second.
    bitrate_bps: u32,
}

/// The AAC profiles FDK AAC both encodes and decodes.
#[derive(Debug, Clone, Copy)]
enum Profile {
    /// AAC-LC.
    Lc,
    /// HE-AAC: AAC-LC with spectral band replication.
    He,
    /// HE-AAC v2: HE-AAC with parametric stereo.
    HeV2,
}

impl Profile {
    /// The least signal-to-noise ratio in decibels between the C library's
    /// output and the port's.
    fn floor_db(self) -> f64 {
        match self {
            Self::Lc => f64::INFINITY,
            Self::He | Self::HeV2 => 55.0,
        }
    }
}

/// An encoded stream of raw access units.
struct Encoded {
    /// The AudioSpecificConfig.
    config: Vec<u8>,
    /// The access units, in order.
    units: Vec<Vec<u8>>,
}

/// Two seconds of a voiced, vowel-like sound with pauses and breath noise.
fn speech(setup: Setup) -> Vec<i16> {
    let rate = f64::from(setup.rate_hz);
    let mut noise = 1u32;
    let mut pcm = Vec::new();
    for frame in 0..setup.rate_hz * 2 {
        let t = f64::from(frame) / rate;
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let breath = f64::from(noise >> 16) / 32_768.0 - 1.0;
        let pitch = 120.0 + 15.0 * (t * 2.0).sin();
        let voice: f64 = (1..16u32)
            .map(|n| (std::f64::consts::TAU * pitch * f64::from(n) * t).sin() / f64::from(n))
            .sum();
        let loudness = (t * 9.0).sin().max(0.0);
        for channel in 0..setup.channels {
            let side = 1.0 - 0.3 * f64::from(channel);
            let sample = side * (voice * loudness * 0.3 + breath * 0.01);
            pcm.push((sample * 32_767.0) as i16);
        }
    }
    pcm
}

/// `pcm` encoded by the C library, set up as the M4B packager sets up the
/// port.
fn encode_c(setup: Setup, pcm: &[i16]) -> Encoded {
    let encoder = enc::Encoder::new(enc::EncoderParams {
        bit_rate: enc::BitRate::Cbr(setup.bitrate_bps),
        sample_rate: setup.rate_hz,
        transport: enc::Transport::Raw,
        channels: match setup.channels {
            1 => enc::ChannelMode::Mono,
            _ => enc::ChannelMode::Stereo,
        },
        audio_object_type: match setup.profile {
            Profile::Lc => enc::AudioObjectType::Mpeg4LowComplexity,
            Profile::He => enc::AudioObjectType::Mpeg4HeAac,
            Profile::HeV2 => enc::AudioObjectType::Mpeg4HeAacV2,
        },
    })
    .expect("C encoder");
    let info = encoder.info().expect("info");
    let config = info.confBuf[..info.confSize as usize].to_vec();
    let frame = (info.frameLength * info.inputChannels) as usize;
    let mut out = vec![0; 8_192];
    let mut units = Vec::new();
    for chunk in pcm.chunks_exact(frame) {
        let encoded = encoder.encode(chunk, &mut out).expect("encode");
        assert_eq!(encoded.input_consumed, frame);
        if encoded.output_size > 0 {
            units.push(out[..encoded.output_size].to_vec());
        }
    }
    Encoded { config, units }
}

/// `pcm` encoded by the port, set up as the M4B packager sets it up.
fn encode_rust(setup: Setup, pcm: &[i16]) -> Encoded {
    let mut encoder = encoder::Encoder::builder()
        .aot(match setup.profile {
            Profile::Lc => encoder::Aot::AacLc,
            Profile::He => encoder::Aot::HeAac,
            Profile::HeV2 => encoder::Aot::HeAacV2,
        })
        .bitrate(encoder::Bitrate::Cbr(setup.bitrate_bps))
        .sample_rate(setup.rate_hz)
        .transport(encoder::Transport::Raw)
        .sbr_mode(encoder::SbrMode::Disabled)
        .channel_mode(match setup.channels {
            1 => encoder::ChannelMode::Mono,
            _ => encoder::ChannelMode::Stereo,
        })
        .build()
        .expect("Rust encoder");
    let info = encoder.info().expect("info");
    let config = info.config().to_vec();
    let frame = (info.frame_length() * info.input_channels()) as usize;
    let mut out = vec![0; 8_192];
    let mut units = Vec::new();
    for chunk in pcm.chunks_exact(frame) {
        let encoded = encoder.encode(chunk, &mut out).expect("encode");
        assert_eq!(encoded.in_samples(), frame);
        if encoded.out_bytes() > 0 {
            units.push(out[..encoded.out_bytes()].to_vec());
        }
    }
    Encoded { config, units }
}

/// `stream` decoded by the C library.
fn decode_c(stream: &Encoded) -> Vec<i16> {
    let mut decoder = dec::Decoder::new(dec::Transport::Raw);
    decoder.config_raw(&stream.config).expect("config");
    let mut scratch = vec![0; 32_768];
    let mut pcm = Vec::new();
    for unit in &stream.units {
        assert_eq!(decoder.fill(unit).expect("fill"), unit.len());
        decoder.decode_frame(&mut scratch).expect("decode");
        pcm.extend_from_slice(&scratch[..decoder.decoded_frame_size()]);
    }
    pcm
}

/// `stream` decoded by the port.
fn decode_rust(stream: &Encoded) -> Vec<i16> {
    let mut decoder = decoder::Decoder::with_config(&stream.config).expect("config");
    let mut scratch = vec![0; 32_768];
    let mut pcm = Vec::new();
    for unit in &stream.units {
        assert_eq!(decoder.fill(unit).expect("fill"), unit.len());
        let frame = decoder
            .decode_frame(&mut scratch, decoder::DecodeFlags::empty())
            .expect("decode");
        assert_eq!(frame.error(), None);
        pcm.extend_from_slice(frame.samples());
    }
    pcm
}

/// How far `other` is from `reference`, as a signal-to-noise ratio in
/// decibels; infinite when they are the same.
fn snr_db(reference: &[i16], other: &[i16]) -> f64 {
    assert_eq!(reference.len(), other.len());
    let power = |samples: &mut dyn Iterator<Item = f64>| samples.map(|s| s * s).sum::<f64>();
    let signal = power(&mut reference.iter().map(|s| f64::from(*s)));
    let noise = power(
        &mut reference
            .iter()
            .zip(other)
            .map(|(a, b)| f64::from(*a) - f64::from(*b)),
    );
    10.0 * (signal / noise).log10()
}

/// The settings compared: the packager's own, and one per HE-AAC profile.
const SETUPS: [Setup; 5] = [
    Setup {
        profile: Profile::Lc,
        rate_hz: 22_050,
        channels: 1,
        bitrate_bps: 64_000,
    },
    Setup {
        profile: Profile::Lc,
        rate_hz: 44_100,
        channels: 1,
        bitrate_bps: 64_000,
    },
    Setup {
        profile: Profile::Lc,
        rate_hz: 44_100,
        channels: 2,
        bitrate_bps: 96_000,
    },
    Setup {
        profile: Profile::He,
        rate_hz: 44_100,
        channels: 2,
        bitrate_bps: 48_000,
    },
    Setup {
        profile: Profile::HeV2,
        rate_hz: 44_100,
        channels: 2,
        bitrate_bps: 32_000,
    },
];

#[test]
fn the_port_decodes_what_the_c_library_does() {
    for setup in SETUPS {
        let stream = encode_c(setup, &speech(setup));
        let snr = snr_db(&decode_c(&stream), &decode_rust(&stream));
        println!("{setup:?}: decoders {snr:.1} dB apart");
        assert!(snr >= setup.profile.floor_db(), "{setup:?}: {snr:.1} dB");
    }
}

#[test]
fn the_port_encodes_what_the_c_library_does() {
    for setup in SETUPS {
        let pcm = speech(setup);
        let (theirs, ours) = (encode_c(setup, &pcm), encode_rust(setup, &pcm));
        assert_eq!(ours.config, theirs.config, "{setup:?}");
        assert_eq!(ours.units.len(), theirs.units.len(), "{setup:?}");
        let snr = snr_db(&decode_c(&theirs), &decode_c(&ours));
        println!("{setup:?}: encoders {snr:.1} dB apart");
        assert!(snr >= setup.profile.floor_db(), "{setup:?}: {snr:.1} dB");
    }
}
