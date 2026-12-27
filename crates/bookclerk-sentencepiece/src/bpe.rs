//! Byte-pair encoding: a text's characters are merged pair by pair into
//! ever longer pieces, the pair with the best score first.
//!
//! The text is first cut wherever no piece spans two neighboring
//! characters, so each merge looks at a chunk of a word or so rather than
//! at the whole text.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::model::Model;
use crate::trie::{Trie, ROOT};

/// ASCII letters looked at together when cutting a text.
const LETTER_RUN: usize = 8;

/// A stretch of the chunk that is, so far, one piece.
#[derive(Clone, Copy)]
struct Symbol {
    /// Where it starts in the chunk.
    start: usize,
    /// Its bytes; zero once it was merged into the symbol before it.
    len: usize,
    /// The symbol before it.
    before: Option<usize>,
    /// The symbol after it.
    after: Option<usize>,
    /// Its piece; `None` for text no piece covers.
    id: Option<u32>,
    /// Its node in the piece trie, from which a longer piece is found;
    /// `None` when no piece starts with it or it must not grow.
    node: Option<u32>,
    /// Whether it may not be merged: a user-defined piece.
    frozen: bool,
}

/// Two neighboring symbols that make a piece together.
#[derive(PartialEq, Eq)]
struct Pair {
    /// Merge order of that piece.
    score: i32,
    /// Index of the first symbol.
    left: usize,
    /// Index of the second symbol.
    right: usize,
    /// Bytes of both when the pair was found. A symbol that changed since
    /// has another length, which shows the pair is out of date.
    len: usize,
    /// The piece they make.
    id: u32,
    /// Its node in the piece trie.
    node: u32,
}

impl Ord for Pair {
    /// The better score is greater, then the pair further left.
    fn cmp(&self, other: &Self) -> Ordering {
        (self.score.cmp(&other.score))
            .then_with(|| other.left.cmp(&self.left))
            .then_with(|| self.len.cmp(&other.len))
            .then_with(|| other.right.cmp(&self.right))
            .then_with(|| self.id.cmp(&other.id))
            .then_with(|| self.node.cmp(&other.node))
    }
}

impl PartialOrd for Pair {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One encoding in progress. The two work lists are kept between chunks so
/// their memory is reused.
struct Encoder<'m> {
    /// The model.
    model: &'m Model,
    /// The trie of every piece.
    pieces: Trie<'m>,
    /// The trie of the user-defined pieces.
    user: Option<Trie<'m>>,
    /// The chunk's symbols, in order.
    symbols: Vec<Symbol>,
    /// Merges that can be made, best first.
    agenda: BinaryHeap<Pair>,
    /// The ids so far.
    ids: Vec<u32>,
}

/// Encodes a text whose spaces are already as the model wants them.
///
/// # Arguments
///
/// * `model` - The model.
/// * `text` - The text.
/// * `limit` - Encoding stops at the end of the chunk that reaches this
///   many ids.
///
/// # Returns
///
/// The ids: all of them, or at least the first `limit`.
pub(crate) fn encode(model: &Model, text: &str, limit: usize) -> Vec<u32> {
    let mut encoder = Encoder {
        model,
        pieces: model.piece_trie(),
        user: model.user_trie(),
        symbols: Vec::new(),
        agenda: BinaryHeap::new(),
        ids: Vec::with_capacity(limit.min(text.len() / 3 + 1)),
    };
    let mut rest = text;
    while !rest.is_empty() && encoder.ids.len() < limit {
        let (chunk, after) = rest.split_at(chunk_len(model, rest));
        encoder.chunk(chunk);
        rest = after;
    }
    encoder.ids
}

/// Bytes of the first chunk of `text`: up to the first place where no
/// piece spans the two characters around it. Never zero for a text that is
/// not empty.
fn chunk_len(model: &Model, text: &str) -> usize {
    let Some(pairs) = model.pair_trie() else {
        return text.len();
    };
    let bytes = text.as_bytes();
    let root = |character: &[u8]| match character {
        [byte] => model.pair_root(*byte),
        _ => pairs.walk(ROOT, character),
    };
    let mut characters = text.chars().map(char::len_utf8);
    let mut at = characters.next().unwrap_or_default();
    let mut node = root(&bytes[..at]);
    while at < bytes.len() {
        // Letters of one word: a cut there would change nothing but cost.
        if let Some(run) = bytes[at..].first_chunk::<LETTER_RUN>() {
            let letters = run.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            if letters > 0 {
                node = model.pair_root(run[letters - 1]);
                at += letters;
                continue;
            }
        }
        let len = text[at..].chars().next().map_or(1, char::len_utf8);
        let next = node
            .and_then(|node| pairs.walk(node, &bytes[at..at + len]))
            .and_then(|node| pairs.value(node));
        if next.is_none() {
            return at;
        }
        node = next;
        at += len;
    }
    at
}

impl Encoder<'_> {
    /// Encodes one chunk onto the ids.
    fn chunk(&mut self, chunk: &str) {
        let whole = self.pieces.get(chunk.as_bytes());
        if let Some(id) = whole.filter(|id| self.model.is_direct(*id)) {
            self.ids.push(id);
            return;
        }
        self.split(chunk);
        self.merge(chunk);
        let mut current = (!self.symbols.is_empty()).then_some(0);
        while let Some(symbol) = current.map(|index| self.symbols[index]) {
            self.emit(symbol, chunk);
            current = symbol.after;
        }
    }

    /// Splits a chunk into characters and user-defined pieces.
    fn split(&mut self, chunk: &str) {
        self.symbols.clear();
        let mut start = 0;
        while let Some(character) = chunk[start..].chars().next() {
            let index = self.symbols.len();
            let user = self
                .user
                .and_then(|user| user.longest_prefix(&chunk.as_bytes()[start..]))
                // A damaged table could end a piece inside a character.
                .filter(|(id, len)| {
                    self.model.is_user_defined(*id) && chunk.is_char_boundary(start + len)
                });
            let (len, id, node, frozen) = if let Some((id, len)) = user {
                (len, Some(id), None, true)
            } else {
                let len = character.len_utf8();
                let node = self
                    .pieces
                    .walk(ROOT, &chunk.as_bytes()[start..start + len]);
                let id = node
                    .and_then(|node| self.pieces.value(node))
                    .filter(|id| self.model.is_text(*id));
                (len, id, node, false)
            };
            start += len;
            self.symbols.push(Symbol {
                start: start - len,
                len,
                before: index.checked_sub(1),
                after: (start < chunk.len()).then_some(index + 1),
                id,
                node,
                frozen,
            });
        }
    }

    /// Notes the merge of two neighboring symbols when it makes a piece.
    fn consider(&mut self, chunk: &str, left: usize, right: usize) {
        let (first, second) = (self.symbols[left], self.symbols[right]);
        if first.frozen || second.frozen {
            return;
        }
        let second_text = &chunk.as_bytes()[second.start..second.start + second.len];
        let Some(node) = first
            .node
            .and_then(|node| self.pieces.walk(node, second_text))
        else {
            return;
        };
        if let Some(id) = self.pieces.value(node).filter(|id| self.model.is_text(*id)) {
            self.agenda.push(Pair {
                score: self.model.score(id),
                left,
                right,
                len: first.len + second.len,
                id,
                node,
            });
        }
    }

    /// Merges symbols until no two neighbors make a piece.
    fn merge(&mut self, chunk: &str) {
        self.agenda.clear();
        for right in 1..self.symbols.len() {
            self.consider(chunk, right - 1, right);
        }
        while let Some(pair) = self.agenda.pop() {
            let (left, right) = (self.symbols[pair.left], self.symbols[pair.right]);
            if left.len == 0 || right.len == 0 || left.len + right.len != pair.len {
                continue;
            }
            self.symbols[pair.right].len = 0;
            self.symbols[pair.left] = Symbol {
                len: pair.len,
                after: right.after,
                id: Some(pair.id),
                node: Some(pair.node),
                ..left
            };
            if let Some(after) = right.after {
                self.symbols[after].before = Some(pair.left);
            }
            if let Some(before) = left.before {
                self.consider(chunk, before, pair.left);
            }
            if let Some(after) = right.after {
                self.consider(chunk, pair.left, after);
            }
        }
    }

    /// Adds a symbol's id. Text no piece covers gives one id a byte when
    /// the model has byte pieces, and otherwise one unknown id for a whole
    /// run of it.
    fn emit(&mut self, symbol: Symbol, chunk: &str) {
        if let Some(id) = symbol.id {
            self.ids.push(id);
            return;
        }
        for byte in &chunk.as_bytes()[symbol.start..symbol.start + symbol.len] {
            if let Some(id) = self.model.byte_id(*byte) {
                self.ids.push(id);
            } else if let Some(unknown) = self.model.unknown_id() {
                if self.ids.last() != Some(&unknown) {
                    self.ids.push(unknown);
                }
            }
        }
    }
}
