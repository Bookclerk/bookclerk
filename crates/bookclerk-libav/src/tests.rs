//! Tests for the demuxer and decoder on bad input. `bookclerk-codecs`
//! compares what they decode with its own decoders.

// Test code: a fixture that does not decode is the test failing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Cursor;

use super::*;

#[test]
fn garbage_is_refused_without_panicking() {
    for bytes in [
        Vec::new(),
        b"not audio at all".to_vec(),
        vec![0u8; 4096],
        ASF_MAGIC.to_vec(),
    ] {
        if let Ok(mut demuxer) = Demuxer::open(Box::new(Cursor::new(bytes))) {
            while let Ok(Some(_)) = demuxer.next_packet() {}
        }
    }
    // A decoder fed noise rejects packets rather than crashing.
    let mut decoder = Decoder::new(&CodecConfig::bare(Codec::Ac3)).expect("decoder");
    for packet in [&[0x0B, 0x77, 0xFF][..], &[0x5A; 3000][..]] {
        let _ = decoder.decode(packet, |_| {});
    }
    assert_eq!(decoder.decode(&[], |_| {}), Err(Error::Decode));
    decoder.flush();
}

#[test]
fn wma_without_its_setup_bytes_is_refused() {
    // WMA cannot open without block_align and the container's setup data.
    assert!(Decoder::new(&CodecConfig::bare(Codec::WmaV2)).is_err());
    let mut config = CodecConfig::bare(Codec::WmaV2);
    config.extradata = vec![0; MAX_EXTRADATA + 1];
    assert_eq!(Decoder::new(&config).err(), Some(Error::Arguments));
}

#[test]
fn codec_numbers_round_trip() {
    for codec in Codec::ALL {
        assert_eq!(Codec::from_number(codec.number()), Some(codec));
        assert!(!codec.name().is_empty());
    }
    assert_eq!(Codec::from_number(0), None);
    assert_eq!(Codec::from_number(9), None);
}

#[test]
fn a_failing_source_is_a_demux_error() {
    /// A source whose every read and seek fails.
    struct Broken;
    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::Other.into())
        }
    }
    impl std::io::Seek for Broken {
        fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
            Err(std::io::ErrorKind::Other.into())
        }
    }
    assert!(Demuxer::open(Box::new(Broken)).is_err());
}
