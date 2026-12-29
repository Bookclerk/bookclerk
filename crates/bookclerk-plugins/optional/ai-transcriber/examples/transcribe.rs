//! Transcribes raw audio with a model directory, through the plugin's own
//! code and outside any jail. The pack builder's `check` step and
//! measurements use it.
//!
//! ```bash
//! ffmpeg -i chapter.mp3 -ac 1 -ar 16000 -f s16le chapter.pcm
//! cargo run --release -p bookclerk-plugin-ai-transcriber --example transcribe -- \
//!     target/model-packs/parakeet-tdt-v3 chapter.pcm 25 4
//! ```
//!
//! The arguments are the model directory, a file of 16 kHz mono signed
//! 16-bit little-endian samples, the seconds of audio per run (25 when left
//! out), the threads a run uses (4 when left out), the language spoken
//! (`-` or left out for a model to go by what it hears) and any number
//! of hints. Each run prints one JSON line: `start_ms`, `text`,
//! `language`, `confidence` and `words` as `[text, start_ms, end_ms]`
//! with times counted from the file's start. A last line gives
//! `audio_ms`, `load_ms` and `run_ms`.

// An example is a command-line tool: it reports on stdout and stderr.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::Path;
use std::time::Instant;

use bookclerk_plugin_ai_transcriber::model::{inspect, load};
use bookclerk_plugin_sdk::ai::speech_samples;

/// Samples per second of the audio file.
const RATE: usize = 16_000;

/// Milliseconds since `start`, capped.
fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(dir), Some(audio)) = (args.first(), args.get(1)) else {
        eprintln!(
            "usage: transcribe <model directory> <pcm file> [seconds per run] [threads] [language or -] [hint]..."
        );
        std::process::exit(2);
    };
    let seconds: usize = args.get(2).map_or(Ok(25), |text| text.parse())?;
    let threads: usize = args.get(3).map_or(Ok(4), |text| text.parse())?;
    let language = args.get(4).map(String::as_str).filter(|tag| *tag != "-");
    let hints = args.get(5..).unwrap_or_default();

    let started = Instant::now();
    let model = load(&inspect(Path::new(dir))?, threads)?;
    let load_ms = elapsed_ms(started);

    let samples = speech_samples(&std::fs::read(audio)?);
    let started = Instant::now();
    let mut offset_ms = 0u64;
    for chunk in samples.chunks(seconds.max(1).saturating_mul(RATE)) {
        let heard = model.transcribe(chunk, language, hints)?;
        let transcript = heard.transcript;
        let words: Vec<serde_json::Value> = transcript
            .words
            .iter()
            .map(|word| {
                serde_json::json!([
                    word.text,
                    offset_ms + u64::from(word.start_ms),
                    offset_ms + u64::from(word.end_ms)
                ])
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "start_ms": offset_ms,
                "text": transcript.text,
                "language": heard.language,
                "confidence": transcript.confidence,
                "words": words,
            })
        );
        let chunk_ms = u64::try_from(chunk.len()).unwrap_or(u64::MAX) * 1000 / 16_000;
        offset_ms = offset_ms.saturating_add(chunk_ms);
    }
    println!(
        "{}",
        serde_json::json!({
            "audio_ms": offset_ms,
            "load_ms": load_ms,
            "run_ms": elapsed_ms(started),
        })
    );
    Ok(())
}
