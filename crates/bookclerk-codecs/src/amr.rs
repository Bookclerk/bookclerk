//! Raw AMR files (`#!AMR`), decoded a minute at a time.
//!
//! karbon-audio reads a raw AMR file to its end before the first sample,
//! which for a recording on a remote destination means downloading all of it
//! to hear any. [`AmrReader`] reads the frames itself and hands the decoder
//! one stretch after the other. A stretch starts with the last frames of the
//! one before, whose sound is dropped, so the decoder's filters have settled
//! where the new sound starts, as they have after a seek.
//!
//! The frames are RFC 4867's storage format: a header byte that names one of
//! sixteen kinds of frame, then the bytes that kind has.

use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};

use karbon_audio::decoder::{
    open_audio_decoder_from, AudioBlock, AudioDecoder, AudioPlanes, AudioSpec, DecoderOptions,
    SampleFormat,
};

/// What a narrow-band file starts with.
const NARROW: &[u8] = b"#!AMR\n";
/// What a wide-band file starts with.
const WIDE: &[u8] = b"#!AMR-WB\n";
/// Bytes after the header, by kind of narrow-band frame.
const NARROW_BYTES: [usize; 16] = [12, 13, 15, 17, 19, 20, 26, 31, 5, 0, 0, 0, 0, 0, 0, 0];
/// Bytes after the header, by kind of wide-band frame.
const WIDE_BYTES: [usize; 16] = [17, 23, 32, 36, 40, 46, 50, 58, 60, 5, 0, 0, 0, 0, 0, 0];
/// Frames decoded before the sound wanted: two seconds, as karbon-audio's
/// own seek does.
const LEAD: usize = 100;
/// New frames in a stretch: a minute.
const STRETCH: usize = 3_000;
/// Frames between two places a seek can go back to.
const STEP: u64 = 500;

/// The decoder of a raw AMR file.
pub(crate) struct AmrReader<S> {
    /// The file.
    source: BufReader<S>,
    /// What the file starts with, and each stretch too.
    magic: &'static [u8],
    /// Bytes after the header, by kind of frame.
    sizes: &'static [usize; 16],
    /// Rate and format of the sound.
    spec: AudioSpec,
    /// Samples per frame (20 ms).
    frame_len: u64,
    /// The length in samples, guessed from the first stretch.
    estimate: Option<u64>,
    /// Where every [`STEP`]th frame is, as far as the file has been read.
    places: Vec<u64>,
    /// Frames before the read position.
    frame: u64,
    /// The offset of the read position.
    offset: u64,
    /// The last frames read, headers included: the next stretch's lead.
    last: Vec<Vec<u8>>,
    /// The decoder of the stretch being heard.
    stretch: Option<Box<dyn AudioDecoder>>,
    /// The samples handed out last.
    plane: [Vec<i32>; 1],
}

/// The error for a file that is not raw AMR.
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not an AMR file")
}

/// Whether `head` starts a raw AMR file of one channel.
pub(crate) fn is_amr(head: &[u8]) -> bool {
    head.starts_with(NARROW) || head.starts_with(WIDE)
}

impl<S: Read + Seek> AmrReader<S> {
    /// Opens the file in `source` and reads its first minute.
    ///
    /// # Errors
    ///
    /// The source's, or [`io::ErrorKind::InvalidData`] when it is not a raw
    /// AMR file with at least one frame.
    pub(crate) fn open(mut source: S) -> io::Result<Self> {
        let file_len = source.seek(SeekFrom::End(0))?;
        source.rewind()?;
        let mut source = BufReader::with_capacity(16 << 10, source);
        let mut head = Vec::new();
        (&mut source)
            .take(u64::try_from(WIDE.len()).map_err(io::Error::other)?)
            .read_to_end(&mut head)?;
        let (magic, sizes, sample_rate, frame_len) = if head.starts_with(NARROW) {
            (NARROW, &NARROW_BYTES, 8_000, 160)
        } else if head.starts_with(WIDE) {
            (WIDE, &WIDE_BYTES, 16_000, 320)
        } else {
            return Err(invalid());
        };
        let offset = u64::try_from(magic.len()).map_err(io::Error::other)?;
        source.seek(SeekFrom::Start(offset))?;
        let mut reader = Self {
            source,
            magic,
            sizes,
            spec: AudioSpec {
                sample_rate,
                channels: 1,
                format: SampleFormat::Int { bits: 16 },
            },
            frame_len,
            estimate: None,
            places: Vec::new(),
            frame: 0,
            offset,
            last: Vec::new(),
            stretch: None,
            plane: [Vec::new()],
        };
        if !reader.next_stretch(0)? {
            return Err(invalid());
        }
        // Exact when the file ends here, or when every frame is the same size.
        let (read, all) = (reader.offset - offset, file_len.saturating_sub(offset));
        let samples = u128::from(reader.frame * frame_len) * u128::from(all.max(read));
        reader.estimate = u64::try_from(samples / u128::from(read.max(1))).ok();
        Ok(reader)
    }

    /// Reads the next frame, header included, or `None` at the end. A frame
    /// that is cut short is left out.
    ///
    /// # Errors
    ///
    /// The source's.
    fn read_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut frame = Vec::with_capacity(64);
        if (&mut self.source).take(1).read_to_end(&mut frame)? == 0 {
            return Ok(None);
        }
        let size = self.sizes[usize::from(frame[0] >> 3 & 0x0F)];
        let wanted = u64::try_from(size).map_err(io::Error::other)?;
        if (&mut self.source).take(wanted).read_to_end(&mut frame)? < size {
            return Ok(None);
        }
        if self.frame.is_multiple_of(STEP)
            && u64::try_from(self.places.len()).is_ok_and(|len| len == self.frame / STEP)
        {
            self.places.push(self.offset);
        }
        self.frame += 1;
        self.offset += 1 + wanted;
        Ok(Some(frame))
    }

    /// Opens the decoder of the next stretch, to be heard from `skip` samples
    /// after [`Self::last`].
    ///
    /// # Returns
    ///
    /// Whether the file has more frames.
    ///
    /// # Errors
    ///
    /// The source's or the decoder's.
    fn next_stretch(&mut self, skip: u64) -> io::Result<bool> {
        self.stretch = None;
        let mut frames = std::mem::take(&mut self.last);
        let lead = frames.len();
        while frames.len() < lead + STRETCH {
            let Some(frame) = self.read_frame()? else {
                break;
            };
            frames.push(frame);
        }
        if frames.len() == lead {
            return Ok(false);
        }
        let mut bytes = self.magic.to_vec();
        frames.iter().for_each(|frame| bytes.extend(frame));
        let mut decoder =
            open_audio_decoder_from(Box::new(Cursor::new(bytes)), DecoderOptions::default())?;
        let heard = u64::try_from(lead).map_err(io::Error::other)? * self.frame_len + skip;
        if heard > 0 {
            decoder.seek(heard)?;
        }
        self.stretch = Some(decoder);
        self.last = frames.split_off(frames.len().saturating_sub(LEAD));
        Ok(true)
    }
}

impl<S: Read + Seek + Send> AudioDecoder for AmrReader<S> {
    fn spec(&self) -> AudioSpec {
        self.spec
    }

    fn total_frames(&self) -> Option<u64> {
        None
    }

    fn estimated_total_frames(&self) -> Option<u64> {
        self.estimate
    }

    fn next_block(&mut self) -> io::Result<Option<AudioBlock<'_>>> {
        self.plane[0].clear();
        while let Some(stretch) = &mut self.stretch {
            let Some(block) = stretch.next_block()? else {
                self.next_stretch(0)?;
                continue;
            };
            let AudioPlanes::Int([samples, ..]) = block.planes else {
                return Err(invalid());
            };
            self.plane[0].extend(samples.iter().take(block.frames));
            return Ok(Some(AudioBlock {
                spec: self.spec,
                frames: self.plane[0].len(),
                planes: AudioPlanes::Int(&self.plane),
            }));
        }
        Ok(None)
    }

    fn seek(&mut self, sample: u64) -> io::Result<u64> {
        let wanted = sample / self.frame_len;
        let first = wanted.saturating_sub(u64::try_from(LEAD).map_err(io::Error::other)?);
        // From the nearest place known, frame by frame: their sizes differ.
        let known = u64::try_from(self.places.len()).map_err(io::Error::other)?;
        let place = (first / STEP).min(known.saturating_sub(1));
        let at = usize::try_from(place).map_err(io::Error::other)?;
        let offset = *self.places.get(at).ok_or_else(invalid)?;
        self.source.seek(SeekFrom::Start(offset))?;
        (self.frame, self.offset) = (place * STEP, offset);
        self.stretch = None;
        self.last.clear();
        while self.frame < wanted {
            let lead = self.frame >= first;
            let Some(frame) = self.read_frame()? else {
                self.last.clear();
                return Ok(self.frame * self.frame_len);
            };
            if lead {
                self.last.push(frame);
            }
        }
        let skip = sample % self.frame_len;
        if self.next_stretch(skip)? {
            Ok(sample)
        } else {
            Ok(wanted * self.frame_len)
        }
    }
}

#[cfg(test)]
#[path = "amr_tests.rs"]
mod tests;
