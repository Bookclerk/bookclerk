//! Prints the tokens a speech model's vocabulary gives for texts, through
//! the plugin's own code. The pack builder's `check` step compares them
//! with the published tokenizer's.
//!
//! ```bash
//! echo '["Jane Eyre", "Charlotte Brontë"]' | cargo run --release \
//!     -p bookclerk-plugin-ai-transcriber --example hint_tokens -- \
//!     target/model-packs/out/whisper-large-v3-turbo
//! ```
//!
//! The argument is the model directory. Standard input is a JSON list of
//! texts; standard output is a JSON list with the token ids of each.

// An example is a command-line tool: it reports on stdout and stderr.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::Path;

use bookclerk_plugin_ai_transcriber::model::{inspect, load};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("usage: hint_tokens <model directory> < texts.json");
        std::process::exit(2);
    };
    let model = load(&inspect(Path::new(&dir))?, 1)?;
    let texts: Vec<String> = serde_json::from_reader(std::io::stdin().lock())?;
    let tokens: Vec<Vec<u32>> = texts
        .iter()
        .map(|text| model.hint_tokens(text).ok_or("this model takes no hints"))
        .collect::<Result<_, _>>()?;
    println!("{}", serde_json::to_string(&tokens)?);
    Ok(())
}
