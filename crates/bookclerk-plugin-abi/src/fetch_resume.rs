//! The host's rules for appending a guest's streamed bytes to a file it
//! kept from an earlier attempt.
//!
//! A storefront's `fetchTitle` reply says where each body starts
//! (`startOffset`), how long the whole file is (`size`) and which version it
//! is (`validator`). All three come from the guest. The host drain asks
//! [`check_resume_start`] whether a body may continue a held file, and feeds
//! every chunk through a [`BodyLength`] so a body never writes past the size
//! it declared. Both are sans-IO, so the `fetch_resume` fuzz target drives
//! the same code the drain runs.

use std::fmt;

/// What the host recorded about a held file when an earlier attempt wrote
/// it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeldFile<'a> {
    /// The guest's validator for the file then, if it sent one.
    pub validator: Option<&'a str>,
    /// The guest's declared total size of the file then, in bytes.
    pub size: Option<u64>,
}

/// A body's claim about where it starts and what it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BodyStart<'a> {
    /// Byte of the file the body's first byte is (`startOffset`).
    pub start_offset: u64,
    /// The guest's validator for the file now.
    pub validator: Option<&'a str>,
    /// The guest's declared total size of the file now, in bytes.
    pub size: Option<u64>,
}

/// Why a body may not continue a held file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartRefused {
    /// The body starts past the size it declares for the whole file.
    PastSize,
    /// The host offered no resume for the file.
    NotOffered,
    /// The host offered another offset than the body starts at.
    OtherOffset,
    /// The host holds no record of the earlier file.
    NoRecord,
    /// The validator, or without one the size, differs from the earlier
    /// file's.
    Changed,
}

impl fmt::Display for StartRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PastSize => "that is past the file's declared size",
            Self::NotOffered => "the host offered no resume for it",
            Self::OtherOffset => "the host offered a different offset",
            Self::NoRecord => "the host holds no record of the earlier file",
            Self::Changed => "the file changed since the earlier attempt",
        })
    }
}

/// Whether a body may start where it says.
///
/// A body may start at 0 (the guest starts the file over, and the held bytes
/// are dropped) or at exactly the offset the host offered for that file, and
/// never past the size it declares (the host would keep more bytes than the
/// whole file has).
/// Resuming at a nonzero offset also needs the file to be the same one: its
/// validator must equal the held one, or, when the earlier attempt had no
/// validator, both attempts must declare the same size.
///
/// # Arguments
///
/// * `body` - Where the body starts and what it says the file is.
/// * `offered` - The offset the host offered for this file, if any.
/// * `held` - What the host recorded about the held file, if anything.
///
/// # Errors
///
/// Returns the reason when the start is refused.
pub fn check_resume_start(
    body: BodyStart<'_>,
    offered: Option<u64>,
    held: Option<HeldFile<'_>>,
) -> Result<(), StartRefused> {
    if body.start_offset == 0 {
        return Ok(());
    }
    if body.size.is_some_and(|size| body.start_offset > size) {
        return Err(StartRefused::PastSize);
    }
    let offered = offered.ok_or(StartRefused::NotOffered)?;
    if offered != body.start_offset {
        return Err(StartRefused::OtherOffset);
    }
    let held = held.ok_or(StartRefused::NoRecord)?;
    let same = match held.validator {
        Some(was) => body.validator == Some(was),
        None => held.size.is_some() && held.size == body.size,
    };
    if same {
        Ok(())
    } else {
        Err(StartRefused::Changed)
    }
}

/// How a body's bytes broke its declared size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LengthBroken {
    /// A chunk would take the file past its declared size; none of that
    /// chunk may be written.
    Overrun {
        /// The declared size, in bytes.
        size: u64,
    },
    /// The body ended before the declared size.
    Short {
        /// Byte of the file the body ended at.
        at: u64,
        /// The declared size, in bytes.
        size: u64,
    },
}

/// Tracks a body's position in its file against the size it declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BodyLength {
    /// Byte of the file the next chunk starts at.
    position: u64,
    /// The declared total size, if any.
    size: Option<u64>,
}

impl BodyLength {
    /// A tracker for a body starting at `start_offset` of a file declared
    /// `size` bytes long.
    ///
    /// # Arguments
    ///
    /// * `start_offset` - Byte of the file the body starts at.
    /// * `size` - The declared total size, if any.
    #[must_use]
    pub fn new(start_offset: u64, size: Option<u64>) -> Self {
        Self {
            position: start_offset,
            size,
        }
    }

    /// Byte of the file the next chunk starts at.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Accepts a chunk of `len` bytes, or refuses it whole when it would
    /// take the file past its declared size. A refused chunk leaves the
    /// position where it was.
    ///
    /// # Errors
    ///
    /// Returns [`LengthBroken::Overrun`] when the chunk runs past the size.
    pub fn push(&mut self, len: u64) -> Result<(), LengthBroken> {
        let next = self.position.checked_add(len);
        if let Some(size) = self.size {
            // An end past `u64::MAX` is past any declared size too.
            match next {
                Some(end) if end <= size => {}
                _ => return Err(LengthBroken::Overrun { size }),
            }
        }
        self.position = next.unwrap_or(u64::MAX);
        Ok(())
    }

    /// Checks the body ended at its declared size.
    ///
    /// # Errors
    ///
    /// Returns [`LengthBroken::Short`] when it ended before it.
    pub fn finish(&self) -> Result<(), LengthBroken> {
        match self.size {
            Some(size) if self.position < size => Err(LengthBroken::Short {
                at: self.position,
                size,
            }),
            _ => Ok(()),
        }
    }
}
