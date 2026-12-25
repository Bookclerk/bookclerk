//! Where the frames of an AC-3 or E-AC-3 stream are and how they are laid
//! out, from their headers alone (ETSI TS 102 366, 4.3 and E.1.3).
//!
//! karbon-audio decodes a whole stream at the rate and channels of its first
//! frame: later frames at another rate become noise, and channels it did not
//! expect are dropped, both without an error. [`Watch`] reads along and says
//! when the stream changes, so the decode ends with an error instead of
//! damaged audio. [`starts_cleanly`] finds a packet it can start from.

use std::io::{self, Read, Seek, SeekFrom};

use symphonia::core::audio::Position;

/// Bytes of a frame that say everything [`Header`] holds.
const HEADER_LEN: usize = 8;
/// AC-3 bit rates in kbit/s, by half of `frmsizecod`.
const BIT_RATES: [usize; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];
/// Sample rates in Hz, by `fscod`.
const SAMPLE_RATES: [u32; 3] = [48_000, 44_100, 32_000];

/// Which part of the stream a frame carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// The main channels of the first program, which is the one decoded.
    Main,
    /// More channels of the program before it.
    Dependent,
    /// The main channels of another program.
    Other,
}

/// What a frame's first bytes say of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    /// The frame's length in bytes; at least [`HEADER_LEN`].
    len: usize,
    /// Whether it is E-AC-3.
    enhanced: bool,
    /// What it carries.
    role: Role,
    /// Samples per second.
    rate: u32,
    /// The channel mode (`acmod`) with the LFE channel as the lowest bit.
    channels: u8,
}

impl Header {
    /// Reads a header, or `None` when `bytes` is not the start of a frame.
    fn parse(bytes: &[u8; HEADER_LEN]) -> Option<Self> {
        if bytes[..2] != [0x0B, 0x77] {
            return None;
        }
        let rate_code = usize::from(bytes[4] >> 6);
        match bytes[5] >> 3 {
            version @ 0..=10 => {
                let size_code = usize::from(bytes[4] & 0x3F);
                let kbits = BIT_RATES.get(size_code / 2)?;
                let words = match rate_code {
                    0 => kbits * 2,
                    1 => kbits * 320 / 147 + size_code % 2,
                    2 => kbits * 3,
                    _ => return None,
                };
                let mode = bytes[6] >> 5;
                // Mix levels, each two bits, come between the mode and LFE.
                let mut before_lfe = 0;
                if mode & 1 != 0 && mode != 1 {
                    before_lfe += 2;
                }
                if mode & 4 != 0 {
                    before_lfe += 2;
                }
                if mode == 2 {
                    before_lfe += 2;
                }
                let rest = u16::from_be_bytes([bytes[6], bytes[7]]);
                let lfe = rest >> (12 - before_lfe) & 1 != 0;
                Some(Self {
                    len: words * 2,
                    enhanced: false,
                    role: Role::Main,
                    // Versions 9 and 10 are the half and quarter rates.
                    rate: SAMPLE_RATES[rate_code] >> version.saturating_sub(8),
                    channels: mode << 1 | u8::from(lfe),
                })
            }
            11..=16 => {
                let role = match (bytes[2] >> 6, bytes[2] >> 3 & 7) {
                    (3, _) => return None,
                    (1, _) => Role::Dependent,
                    (_, 0) => Role::Main,
                    _ => Role::Other,
                };
                let words = usize::from(u16::from_be_bytes([bytes[2] & 7, bytes[3]])) + 1;
                let rate = match SAMPLE_RATES.get(rate_code) {
                    Some(rate) => *rate,
                    None => SAMPLE_RATES.get(usize::from(bytes[4] >> 4 & 3))? / 2,
                };
                Some(Self {
                    len: words * 2,
                    enhanced: true,
                    role,
                    rate,
                    channels: bytes[4] & 0x0F,
                })
                .filter(|header| header.len >= HEADER_LEN)
            }
            _ => None,
        }
    }

    /// The header `bytes` start with.
    fn at(bytes: &[u8]) -> Option<Self> {
        Self::parse(bytes.first_chunk()?)
    }

    /// Where the speakers of the frame's channels are (table 4.3).
    fn speakers(&self) -> Position {
        let pair = Position::FRONT_LEFT | Position::FRONT_RIGHT;
        let sides = Position::SIDE_LEFT | Position::SIDE_RIGHT;
        let full = match self.channels >> 1 {
            1 => Position::FRONT_CENTER,
            3 => pair | Position::FRONT_CENTER,
            4 => pair | Position::REAR_CENTER,
            5 => pair | Position::FRONT_CENTER | Position::REAR_CENTER,
            6 => pair | sides,
            7 => pair | Position::FRONT_CENTER | sides,
            // Stereo, or two mono channels, which play as a pair.
            _ => pair,
        };
        if self.channels & 1 == 0 {
            full
        } else {
            full | Position::LFE1
        }
    }
}

/// Where the speakers of the channels in the frame `bytes` start with are, or
/// `None` when they do not start with one.
///
/// Dependent frames may add channels that are not among them.
pub(crate) fn speakers(bytes: &[u8]) -> Option<Position> {
    Header::at(bytes).map(|header| header.speakers())
}

/// Whether karbon-audio recognises `bytes`, the start of a track, and starts
/// with the first frame.
///
/// It takes AC-3 from one good header, and E-AC-3 only from three in a row at
/// one rate.
///
/// # Returns
///
/// `None` when `bytes` are too few to tell.
pub(crate) fn starts_cleanly(bytes: &[u8]) -> Option<bool> {
    let mut rate = None;
    let mut rest = bytes;
    for _ in 0..3 {
        if rest.len() < HEADER_LEN {
            return None;
        }
        let Some(header) = Header::at(rest) else {
            return Some(false);
        };
        if !header.enhanced {
            return Some(rate.is_none());
        }
        if *rate.get_or_insert(header.rate) != header.rate {
            return Some(false);
        }
        // Exactly at the end, or past it, the next header is still to come.
        rest = rest.get(header.len..).unwrap_or_default();
    }
    Some(true)
}

/// The layout of the frames that are heard together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Unit {
    /// Samples per second.
    rate: u32,
    /// [`Header::channels`] of the main frame.
    channels: u8,
    /// How many dependent frames add channels to it.
    dependents: u8,
}

/// The stream changed its sample rate or channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the audio changes its sample rate or channels partway")
    }
}

impl std::error::Error for Changed {}

impl Changed {
    /// Whether `err` is this one.
    pub(crate) fn is(err: &io::Error) -> bool {
        err.get_ref().is_some_and(|inner| inner.is::<Self>())
    }
}

/// Reads along with a stream and says when its layout changes.
///
/// A damaged frame must not look like a change, so a layout counts once two
/// units in a row, each ending exactly where the next starts, have it.
#[derive(Debug, Default)]
pub(crate) struct Watch {
    /// The start of a frame, up to [`Self::filled`].
    head: [u8; HEADER_LEN],
    /// Bytes of [`Self::head`] read.
    filled: usize,
    /// Bytes to pass over to reach the next frame.
    skip: usize,
    /// The unit being read, when it followed another frame or a sync word.
    unit: Option<Unit>,
    /// Whether the frames being read belong to another program.
    other: bool,
    /// The unit before it, when nothing came between them.
    previous: Option<Unit>,
    /// The layout the stream has.
    stream: Option<Unit>,
}

impl Watch {
    /// Goes on somewhere else in the same stream.
    fn moved(&mut self) {
        *self = Self {
            stream: self.stream,
            ..Self::default()
        };
    }

    /// Reads the next `bytes` of the stream.
    ///
    /// # Errors
    ///
    /// [`Changed`] when the layout is not what it was.
    pub(crate) fn feed(&mut self, mut bytes: &[u8]) -> Result<(), Changed> {
        while !bytes.is_empty() {
            let passed = self.skip.min(bytes.len());
            self.skip -= passed;
            bytes = &bytes[passed..];
            let taken = bytes.len().min(HEADER_LEN - self.filled);
            self.head[self.filled..self.filled + taken].copy_from_slice(&bytes[..taken]);
            self.filled += taken;
            bytes = &bytes[taken..];
            if self.filled < HEADER_LEN {
                return Ok(());
            }
            if let Some(header) = Header::parse(&self.head) {
                self.filled = 0;
                self.skip = header.len - HEADER_LEN;
                self.frame(header)?;
            } else {
                // Lost: look for the next sync word, byte by byte.
                self.unit = None;
                self.previous = None;
                let next = self.head[1..].iter().position(|byte| *byte == 0x0B);
                let drop = next.map_or(HEADER_LEN, |at| at + 1);
                self.head.copy_within(drop.., 0);
                self.filled = HEADER_LEN - drop;
            }
        }
        Ok(())
    }

    /// Adds a frame to the unit it belongs to.
    ///
    /// # Errors
    ///
    /// [`Changed`] when it ends a second unit in a row with another layout.
    fn frame(&mut self, header: Header) -> Result<(), Changed> {
        match header.role {
            Role::Other => self.other = true,
            Role::Dependent => {
                if let Some(unit) = self.unit.as_mut().filter(|_| !self.other) {
                    unit.dependents = unit.dependents.saturating_add(1);
                }
            }
            Role::Main => {
                self.other = false;
                let ended = self.unit.replace(Unit {
                    rate: header.rate,
                    channels: header.channels,
                    dependents: 0,
                });
                if let Some(unit) = ended.filter(|_| ended == self.previous) {
                    if *self.stream.get_or_insert(unit) != unit {
                        return Err(Changed);
                    }
                }
                self.previous = ended;
            }
        }
        Ok(())
    }
}

/// A raw stream that ends with an error where [`Watch`] sees it change.
pub(crate) struct Watched<S> {
    /// The stream.
    source: S,
    /// Reads along with it.
    watch: Watch,
}

impl<S> Watched<S> {
    /// Watches `source`.
    pub(crate) fn new(source: S) -> Self {
        Self {
            source,
            watch: Watch::default(),
        }
    }
}

impl<S: Read> Read for Watched<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = self.source.read(buf)?;
        self.watch.feed(&buf[..len]).map_err(io::Error::other)?;
        Ok(len)
    }
}

impl<S: Seek> Seek for Watched<S> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.watch.moved();
        self.source.seek(pos)
    }
}

#[cfg(test)]
#[path = "ac3_tests.rs"]
mod tests;
