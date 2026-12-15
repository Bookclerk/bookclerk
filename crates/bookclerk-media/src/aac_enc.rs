//! AAC-LC in ADTS, encoded by FDK-AAC with every frame the same size, for
//! book samples whose size is stated before they are encoded
//! ([`crate::sample_enc`]).
//!
//! The `fdk-aac` crate's safe encoder offers no way to set the peak bit
//! rate, so this module drives `fdk-aac-sys` directly. Setting the peak to
//! the average leaves the encoder no bit reservoir: at a bit rate whose
//! frames come to a whole number of bytes, every ADTS frame is exactly
//! that long (the encoder fills a frame it would leave short).
//!
//! The library is the same one the decoder and the M4B packager use, and
//! runs only inside the confined media worker.

use std::ffi::{c_int, c_void};

use fdk_aac_sys as sys;

use crate::error::{MediaError, Result};

/// Samples per channel in one AAC-LC frame.
pub(crate) const AAC_FRAME_SAMPLES: u64 = 1024;

/// Samples per channel FDK-AAC holds back before the first frame that
/// carries audio (its codec delay for AAC-LC).
pub(crate) const AAC_ENCODER_DELAY: u64 = 2048;

/// `AACENC_AOT` value for MPEG-4 AAC-LC.
const AOT_AAC_LC: u32 = 2;

/// `AACENC_TRANSMUX` value for ADTS.
const TRANSPORT_ADTS: u32 = 2;

/// A constant frame size AAC-LC encoder fed interleaved PCM in pieces.
pub(crate) struct AacStream {
    /// The open encoder.
    handle: Handle,
    /// Interleaved channels in the PCM fed (1 or 2).
    channels: usize,
    /// PCM not yet a whole frame.
    pending: Vec<i16>,
    /// Buffer the encoder writes one frame into.
    out: Vec<u8>,
    /// Whether the end of the input was signalled.
    flushed: bool,
}

/// An `aacEncOpen` handle, closed on drop.
struct Handle(sys::HANDLE_AACENCODER);

// SAFETY: the handle is owned by one `AacStream` and used through `&mut`
// only, never shared; FDK-AAC keeps no thread-local state.
#[allow(unsafe_code)]
unsafe impl Send for Handle {}

impl Drop for Handle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful `aacEncOpen` and is
        // closed once, here.
        unsafe {
            sys::aacEncClose(&raw mut self.0);
        }
    }
}

/// An FDK-AAC status as a media error.
fn fdk_error(what: &str, code: sys::AACENC_ERROR) -> MediaError {
    MediaError::Native(format!("fdk-aac {what}: error {code:#x}"))
}

impl AacStream {
    /// An encoder for `channels` channels at `rate_hz`, at `bitrate_bps`
    /// with every frame the same size.
    ///
    /// # Arguments
    ///
    /// * `rate_hz` - A sample rate AAC-LC encodes at.
    /// * `channels` - 1 or 2.
    /// * `bitrate_bps` - The bit rate; frames are a whole number of bytes
    ///   only when `bitrate_bps * 1024 / 8` is a multiple of `rate_hz`.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK-AAC refuses a setting, or would
    /// encode at another bit rate or frame length than asked.
    #[allow(unsafe_code)]
    pub(crate) fn new(rate_hz: u32, channels: u8, bitrate_bps: u32) -> Result<Self> {
        let mut raw: sys::HANDLE_AACENCODER = std::ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer; 0 modules means all.
        let opened = unsafe { sys::aacEncOpen(&raw mut raw, 0, u32::from(channels)) };
        if opened != sys::AACENC_ERROR_AACENC_OK {
            return Err(fdk_error("open", opened));
        }
        let handle = Handle(raw);
        let params = [
            (sys::AACENC_PARAM_AACENC_AOT, AOT_AAC_LC),
            (sys::AACENC_PARAM_AACENC_SAMPLERATE, rate_hz),
            (sys::AACENC_PARAM_AACENC_CHANNELMODE, u32::from(channels)),
            (sys::AACENC_PARAM_AACENC_BITRATEMODE, 0),
            (sys::AACENC_PARAM_AACENC_BITRATE, bitrate_bps),
            (sys::AACENC_PARAM_AACENC_PEAK_BITRATE, bitrate_bps),
            (sys::AACENC_PARAM_AACENC_TRANSMUX, TRANSPORT_ADTS),
            (sys::AACENC_PARAM_AACENC_AFTERBURNER, 1),
        ];
        for (param, value) in params {
            // SAFETY: the handle is open; the parameter ids are FDK's own.
            let set = unsafe { sys::aacEncoder_SetParam(handle.0, param, value) };
            if set != sys::AACENC_ERROR_AACENC_OK {
                return Err(fdk_error("parameter", set));
            }
        }
        // SAFETY: a call with no buffers applies the parameters (FDK's
        // documented initialisation call).
        let init = unsafe {
            sys::aacEncEncode(
                handle.0,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        if init != sys::AACENC_ERROR_AACENC_OK {
            return Err(fdk_error("init", init));
        }
        // SAFETY: the handle is open and initialised.
        let actual =
            unsafe { sys::aacEncoder_GetParam(handle.0, sys::AACENC_PARAM_AACENC_BITRATE) };
        if actual != bitrate_bps {
            return Err(MediaError::Native(format!(
                "fdk-aac encodes at {actual} bit/s, not the {bitrate_bps} asked"
            )));
        }
        let mut info = std::mem::MaybeUninit::<sys::AACENC_InfoStruct>::uninit();
        // SAFETY: `info` is a valid out-pointer the call fills on success.
        let got = unsafe { sys::aacEncInfo(handle.0, info.as_mut_ptr()) };
        if got != sys::AACENC_ERROR_AACENC_OK {
            return Err(fdk_error("info", got));
        }
        // SAFETY: `aacEncInfo` succeeded, so it filled the struct.
        let info = unsafe { info.assume_init() };
        if u64::from(info.frameLength) != AAC_FRAME_SAMPLES {
            return Err(MediaError::Native(format!(
                "fdk-aac frame length {} is not {AAC_FRAME_SAMPLES}",
                info.frameLength
            )));
        }
        let out_len = usize::try_from(info.maxOutBufBytes)
            .map_err(|_| MediaError::Native("fdk-aac output buffer size".into()))?;
        Ok(Self {
            handle,
            channels: usize::from(channels),
            pending: Vec::new(),
            out: vec![0; out_len.max(8_192)],
            flushed: false,
        })
    }

    /// Interleaved channels in the PCM fed.
    pub(crate) fn channels(&self) -> usize {
        self.channels
    }

    /// Interleaved samples in one frame.
    fn frame(&self) -> usize {
        // 1024 samples per channel; the cast is exact.
        1024 * self.channels
    }

    /// Encodes `pcm` (interleaved, at the encoder's rate and channels).
    ///
    /// # Returns
    ///
    /// The ADTS frames ready so far, one per entry; often none, since the
    /// encoder holds its delay back.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK-AAC fails.
    pub(crate) fn push(&mut self, pcm: &[i16]) -> Result<Vec<Vec<u8>>> {
        self.pending.extend_from_slice(pcm);
        let mut frames = Vec::new();
        let frame = self.frame();
        while self.pending.len() >= frame {
            let chunk: Vec<i16> = self.pending.drain(..frame).collect();
            let mut at = 0;
            while at < chunk.len() {
                let (consumed, encoded) = self.encode(Some(&chunk[at..]))?;
                if let Some(encoded) = encoded {
                    frames.push(encoded);
                }
                if consumed == 0 {
                    return Err(MediaError::Native("fdk-aac took no input".into()));
                }
                at += consumed;
            }
        }
        Ok(frames)
    }

    /// Encodes the PCM left (padded with silence to a whole frame) and
    /// drains the encoder.
    ///
    /// # Returns
    ///
    /// The last ADTS frames, one per entry.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK-AAC fails.
    pub(crate) fn finish(mut self) -> Result<Vec<Vec<u8>>> {
        let mut frames = Vec::new();
        if !self.pending.is_empty() {
            let mut last = std::mem::take(&mut self.pending);
            last.resize(self.frame(), 0);
            frames.extend(self.push(&last)?);
        }
        self.flushed = true;
        // Each call drains at most one frame; the delay is two frames.
        for _ in 0..64 {
            match self.encode(None)? {
                (_, Some(encoded)) => frames.push(encoded),
                (_, None) => return Ok(frames),
            }
        }
        Err(MediaError::Native("fdk-aac did not finish draining".into()))
    }

    /// One `aacEncEncode` call: `input` samples, or the end of input.
    ///
    /// # Returns
    ///
    /// The interleaved samples it consumed and the frame it wrote, if any.
    ///
    /// # Errors
    ///
    /// [`MediaError::Native`] when FDK-AAC fails; the end of a drained
    /// stream is `(0, None)`, not an error.
    #[allow(unsafe_code)]
    fn encode(&mut self, input: Option<&[i16]>) -> Result<(usize, Option<Vec<u8>>)> {
        let samples = input.unwrap_or(&[]);
        let in_count = c_int::try_from(samples.len())
            .map_err(|_| MediaError::Native("fdk-aac input too large".into()))?;
        let mut in_ptr = samples.as_ptr().cast::<c_void>().cast_mut();
        let mut in_id: c_int = c_int::try_from(sys::AACENC_BufferIdentifier_IN_AUDIO_DATA)
            .map_err(|_| MediaError::Native("fdk-aac buffer id".into()))?;
        let mut in_size: c_int = in_count.saturating_mul(2);
        let mut in_el: c_int = 2;
        let in_desc = sys::AACENC_BufDesc {
            numBufs: 1,
            bufs: &raw mut in_ptr,
            bufferIdentifiers: &raw mut in_id,
            bufSizes: &raw mut in_size,
            bufElSizes: &raw mut in_el,
        };
        let mut out_ptr = self.out.as_mut_ptr().cast::<c_void>();
        let mut out_id: c_int = c_int::try_from(sys::AACENC_BufferIdentifier_OUT_BITSTREAM_DATA)
            .map_err(|_| MediaError::Native("fdk-aac buffer id".into()))?;
        let mut out_size: c_int = c_int::try_from(self.out.len())
            .map_err(|_| MediaError::Native("fdk-aac output buffer size".into()))?;
        let mut out_el: c_int = 1;
        let out_desc = sys::AACENC_BufDesc {
            numBufs: 1,
            bufs: &raw mut out_ptr,
            bufferIdentifiers: &raw mut out_id,
            bufSizes: &raw mut out_size,
            bufElSizes: &raw mut out_el,
        };
        let in_args = sys::AACENC_InArgs {
            numInSamples: if self.flushed { -1 } else { in_count },
            numAncBytes: 0,
        };
        // SAFETY: an all-zero `AACENC_OutArgs` is a valid value of the
        // plain C struct.
        let mut out_args: sys::AACENC_OutArgs = unsafe { std::mem::zeroed() };
        // SAFETY: the descriptors point at live locals and buffers whose
        // sizes they state; FDK reads at most `in_size` bytes of input and
        // writes at most `out_size` bytes of output.
        let status = unsafe {
            sys::aacEncEncode(
                self.handle.0,
                &raw const in_desc,
                &raw const out_desc,
                &raw const in_args,
                &raw mut out_args,
            )
        };
        if status == sys::AACENC_ERROR_AACENC_ENCODE_EOF {
            return Ok((0, None));
        }
        if status != sys::AACENC_ERROR_AACENC_OK {
            return Err(fdk_error("encode", status));
        }
        let consumed = usize::try_from(out_args.numInSamples).unwrap_or(0);
        let written = usize::try_from(out_args.numOutBytes).unwrap_or(0);
        let frame = self
            .out
            .get(..written)
            .filter(|bytes| !bytes.is_empty())
            .map(<[u8]>::to_vec);
        Ok((consumed, frame))
    }
}
