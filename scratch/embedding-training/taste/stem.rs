//! Stems the lines of standard input with the English stemmer the app's word index uses.
use frostem::{Algorithm, Stemmer};
use std::io::BufRead;
fn main() {
    let s = Stemmer::new(Algorithm::English);
    for l in std::io::stdin().lock().lines() {
        println!("{}", s.stem(&l.unwrap()));
    }
}
