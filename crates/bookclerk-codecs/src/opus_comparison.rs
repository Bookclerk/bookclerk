//! Compares `kodecs-opus`, the Opus codec the media worker uses, with
//! libopus, which it is a port of, both ways. libopus (`opusic-c`) is only a
//! test dependency.
//!
//! The port follows libopus's plain C code. The C library picks vector code
//! for the processor it runs on, which rounds differently, so the outputs
//! are close and not the same.

// Test code: a stream that does not encode or decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

/// What one comparison encodes with.
#[derive(Debug, Clone, Copy)]
struct Setup {
    /// Sample rate in hertz.
    rate_hz: u32,
    /// Interleaved channels, 1 or 2.
    channels: u8,
    /// Target bit rate in bits per second.
    bitrate_bps: u32,
}

/// One setting per way Opus codes audio: speech coding, both layers
/// together, and transform coding, in mono and stereo.
const SETUPS: [Setup; 6] = [
    Setup {
        rate_hz: 16_000,
        channels: 1,
        bitrate_bps: 16_000,
    },
    Setup {
        rate_hz: 24_000,
        channels: 1,
        bitrate_bps: 24_000,
    },
    Setup {
        rate_hz: 48_000,
        channels: 1,
        bitrate_bps: 32_000,
    },
    Setup {
        rate_hz: 48_000,
        channels: 1,
        bitrate_bps: 64_000,
    },
    Setup {
        rate_hz: 48_000,
        channels: 2,
        bitrate_bps: 48_000,
    },
    Setup {
        rate_hz: 48_000,
        channels: 2,
        bitrate_bps: 128_000,
    },
];

impl Setup {
    /// The sample rate as the C bindings name it.
    fn c_rate(self) -> opusic_c::SampleRate {
        match self.rate_hz {
            16_000 => opusic_c::SampleRate::Hz16000,
            24_000 => opusic_c::SampleRate::Hz24000,
            _ => opusic_c::SampleRate::Hz48000,
        }
    }

    /// The channels as the C bindings name them.
    fn c_channels(self) -> opusic_c::Channels {
        match self.channels {
            1 => opusic_c::Channels::Mono,
            _ => opusic_c::Channels::Stereo,
        }
    }

    /// Interleaved samples in a 20 ms packet.
    fn packet_samples(self) -> usize {
        self.rate_hz as usize / 50 * usize::from(self.channels)
    }
}

/// Two seconds of a voiced, vowel-like sound with pauses and breath noise.
fn speech(setup: Setup) -> Vec<f32> {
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
            pcm.push((side * (voice * loudness * 0.3 + breath * 0.01)) as f32);
        }
    }
    pcm
}

/// `pcm` encoded by libopus at the effort the port has.
fn encode_c(setup: Setup, pcm: &[f32]) -> Vec<Vec<u8>> {
    let mut encoder = opusic_c::Encoder::new(
        setup.c_channels(),
        setup.c_rate(),
        opusic_c::Application::Audio,
    )
    .expect("C encoder");
    encoder
        .set_bitrate(opusic_c::Bitrate::Value(setup.bitrate_bps))
        .expect("bitrate");
    encoder.set_vbr(true).expect("vbr");
    encoder.set_complexity(9).expect("complexity");
    let mut out = vec![0; 4_000];
    pcm.chunks_exact(setup.packet_samples())
        .map(|chunk| {
            let len = encoder
                .encode_float_to_slice(chunk, &mut out)
                .expect("encode");
            out[..len].to_vec()
        })
        .collect()
}

/// `pcm` encoded by the port.
fn encode_rust(setup: Setup, pcm: &[f32]) -> Vec<Vec<u8>> {
    let mut encoder = kodecs_opus::Encoder::new(
        setup.rate_hz,
        setup.channels,
        kodecs_opus::Application::Audio,
    )
    .expect("Rust encoder");
    encoder.set_bitrate(setup.bitrate_bps).expect("bitrate");
    let mut out = vec![0; 4_000];
    pcm.chunks_exact(setup.packet_samples())
        .map(|chunk| {
            let len = encoder.encode_float(chunk, &mut out).expect("encode");
            out[..len].to_vec()
        })
        .collect()
}

/// `packets` decoded by libopus at 48 kHz, 6 dB quieter.
fn decode_c(setup: Setup, packets: &[Vec<u8>]) -> Vec<f32> {
    let mut decoder =
        opusic_c::Decoder::new(setup.c_channels(), opusic_c::SampleRate::Hz48000).expect("decoder");
    decoder.set_gain(-6 * 256).expect("gain");
    let mut scratch = vec![0.0; 5_760 * usize::from(setup.channels)];
    let mut pcm = Vec::new();
    for packet in packets {
        let frames = decoder
            .decode_float_to_slice(packet, &mut scratch, false)
            .expect("decode");
        pcm.extend_from_slice(&scratch[..frames * usize::from(setup.channels)]);
    }
    pcm
}

/// `packets` decoded by the port at 48 kHz, 6 dB quieter.
fn decode_rust(setup: Setup, packets: &[Vec<u8>]) -> Vec<f32> {
    let mapping = kodecs_opus::Mapping::family0(setup.channels).expect("mapping");
    let mut decoder = kodecs_opus::Decoder::new(48_000, &mapping).expect("decoder");
    decoder.set_gain(-6 * 256).expect("gain");
    let mut scratch = vec![0.0; 5_760 * usize::from(setup.channels)];
    let mut pcm = Vec::new();
    for packet in packets {
        let frames = decoder.decode_float(packet, &mut scratch).expect("decode");
        pcm.extend_from_slice(&scratch[..frames * usize::from(setup.channels)]);
    }
    pcm
}

/// How far `other` is from `reference`, as a signal-to-noise ratio in
/// decibels; infinite when they are the same.
fn snr_db(reference: &[f32], other: &[f32]) -> f64 {
    assert_eq!(reference.len(), other.len());
    let signal: f64 = reference.iter().map(|s| f64::from(*s).powi(2)).sum();
    let noise: f64 = reference
        .iter()
        .zip(other)
        .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
        .sum();
    10.0 * (signal / noise).log10()
}

#[test]
fn the_port_decodes_what_libopus_does() {
    for setup in SETUPS {
        let packets = encode_c(setup, &speech(setup));
        let snr = snr_db(&decode_c(setup, &packets), &decode_rust(setup, &packets));
        println!("{setup:?}: decoders {snr:.1} dB apart");
        assert!(snr >= 100.0, "{setup:?}: {snr:.1} dB");
    }
}

#[test]
fn the_port_encodes_what_libopus_does() {
    for setup in SETUPS {
        let pcm = speech(setup);
        let (theirs, ours) = (encode_c(setup, &pcm), encode_rust(setup, &pcm));
        let same = theirs.iter().zip(&ours).filter(|(a, b)| a == b).count();
        let bytes = |packets: &[Vec<u8>]| packets.iter().map(Vec::len).sum::<usize>();
        let (their_bytes, our_bytes) = (bytes(&theirs), bytes(&ours));
        let snr = snr_db(&decode_c(setup, &theirs), &decode_c(setup, &ours));
        println!(
            "{setup:?}: {same} of {} packets the same, {our_bytes} bytes for {their_bytes}, \
             {snr:.1} dB apart",
            theirs.len()
        );
        assert_eq!(ours.len(), theirs.len(), "{setup:?}");
        // A packet of variable size may differ by a few bytes with the
        // vector code the C library picked.
        assert!(our_bytes.abs_diff(their_bytes) * 100 <= their_bytes);
        assert!(snr >= 25.0, "{setup:?}: {snr:.1} dB");
    }
}
