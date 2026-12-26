//! The words of a SQL text as an engine's own tokenizer splits it: which
//! names, keywords and functions stand outside literals and comments.
//!
//! The guest SQL gate reads a statement once, but two engines run it. Where
//! their tokenizers disagree about where a literal or a comment ends, the
//! same bytes name different tables. [`words`] is written from each engine's
//! lexical rules (PostgreSQL "Lexical Structure", SQLite `tokenize.c`) and
//! shares no code with the gate or the lowering, so an oracle can compare
//! the two readings.

use std::collections::BTreeSet;

/// Whose lexical rules to follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// SQLite.
    Sqlite,
    /// PostgreSQL.
    Postgres {
        /// `standard_conforming_strings`: when off, a backslash escapes the
        /// next character inside a plain `'...'`.
        conforming_strings: bool,
    },
}

/// PostgreSQL as every Bookclerk connection sets it up.
pub const POSTGRES: Dialect = Dialect::Postgres {
    conforming_strings: true,
};

/// True for a byte that starts a name in both engines.
fn starts_word(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80
}

/// True for a byte that continues a name in both engines.
fn continues_word(byte: u8) -> bool {
    starts_word(byte) || byte.is_ascii_digit() || byte == b'$'
}

/// Reads one quoted run whose content starts at `at`.
///
/// # Arguments
///
/// * `close` - The closing byte; doubled, it stands for itself (not for
///   SQLite's `]`).
/// * `escapes` - A backslash takes the next byte with it.
///
/// # Returns
///
/// The offset after the closing byte, or `None` when it never closes.
fn quoted_end(sql: &[u8], mut at: usize, close: u8, escapes: bool) -> Option<usize> {
    loop {
        match *sql.get(at)? {
            b'\\' if escapes => at += 2,
            byte if byte == close => {
                if close != b']' && sql.get(at + 1) == Some(&close) {
                    at += 2;
                } else {
                    return Some(at + 1);
                }
            }
            _ => at += 1,
        }
    }
}

/// Offset of the quote that continues a PostgreSQL literal closed just
/// before `at`: literals separated by white space with a line break in it
/// are one literal, read by the first one's rules.
fn continued_literal(sql: &[u8], mut at: usize) -> Option<usize> {
    let mut line_break = false;
    loop {
        match *sql.get(at)? {
            b'\n' | b'\r' => line_break = true,
            b' ' | b'\t' | 0x0b | 0x0c => {}
            b'-' if line_break && sql.get(at + 1) == Some(&b'-') => {
                while !matches!(sql.get(at + 1)?, b'\n' | b'\r') {
                    at += 1;
                }
            }
            b'\'' if line_break => return Some(at),
            _ => return None,
        }
        at += 1;
    }
}

/// The end of a PostgreSQL literal whose content starts at `at`, with every
/// literal that continues it.
fn postgres_literal_end(sql: &[u8], at: usize, escapes: bool) -> Option<usize> {
    let mut end = quoted_end(sql, at, b'\'', escapes)?;
    while let Some(next) = continued_literal(sql, end) {
        end = quoted_end(sql, next + 1, b'\'', escapes)?;
    }
    Some(end)
}

/// The end of a dollar-quoted PostgreSQL literal that starts at `at`, or
/// `None` when no opening tag stands there. An inner `None` means the tag
/// never closes.
fn dollar_quoted_end(sql: &[u8], at: usize) -> Option<Option<usize>> {
    let mut tag_end = at + 1;
    if sql.get(tag_end).copied().is_some_and(starts_word) {
        while sql
            .get(tag_end)
            .copied()
            .is_some_and(|byte| continues_word(byte) && byte != b'$')
        {
            tag_end += 1;
        }
    }
    if sql.get(tag_end) != Some(&b'$') {
        return None;
    }
    let tag = &sql[at..=tag_end];
    let body = tag_end + 1;
    Some(
        sql[body..]
            .windows(tag.len())
            .position(|window| window == tag)
            .map(|found| body + found + tag.len()),
    )
}

/// The end of a comment that starts at `at`; `None` when it never closes.
/// SQLite ends a block comment at the first `*/` or at the end of the text
/// and a line comment only at a line feed. PostgreSQL nests block comments
/// and also ends a line comment at a carriage return.
fn comment_end(sql: &[u8], mut at: usize, dialect: Dialect) -> Option<usize> {
    let postgres = dialect != Dialect::Sqlite;
    if sql[at] == b'-' {
        while let Some(byte) = sql.get(at) {
            if *byte == b'\n' || (postgres && *byte == b'\r') {
                break;
            }
            at += 1;
        }
        return Some(at);
    }
    let mut depth = 0_usize;
    loop {
        match sql.get(at..at + 2) {
            Some(b"/*") if depth == 0 || postgres => {
                depth += 1;
                at += 2;
            }
            Some(b"*/") => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return Some(at);
                }
            }
            Some(_) => at += 1,
            None => return (!postgres).then_some(sql.len()),
        }
    }
}

/// Every word of `sql` outside literals and comments, in lower case: names
/// (quoted or not), keywords and functions.
///
/// # Errors
///
/// Returns what the engine's tokenizer would refuse: a literal, quoted name
/// or comment that never closes, or a second statement.
pub fn words(sql: &str, dialect: Dialect) -> Result<BTreeSet<String>, &'static str> {
    let bytes = sql.as_bytes();
    let postgres = dialect != Dialect::Sqlite;
    let plain_escapes = matches!(
        dialect,
        Dialect::Postgres {
            conforming_strings: false
        }
    );
    let mut out = BTreeSet::new();
    let mut at = 0;
    let mut ended = false;
    while at < bytes.len() {
        let byte = bytes[at];
        let next = bytes.get(at + 1).copied();
        if (byte == b'-' && next == Some(b'-')) || (byte == b'/' && next == Some(b'*')) {
            at = comment_end(bytes, at, dialect).ok_or("unterminated comment")?;
            continue;
        }
        if byte.is_ascii_whitespace() || byte == 0x0b {
            at += 1;
            continue;
        }
        if ended {
            return Err("a second statement");
        }
        let quoted_name = |at: usize, close: u8| -> Result<(String, usize), &'static str> {
            let end = quoted_end(bytes, at, close, false).ok_or("unterminated name")?;
            Ok((sql[at..end - 1].to_lowercase(), end))
        };
        match byte {
            b'\'' if postgres => {
                at = postgres_literal_end(bytes, at + 1, plain_escapes)
                    .ok_or("unterminated literal")?;
            }
            b'\'' => {
                at = quoted_end(bytes, at + 1, b'\'', false).ok_or("unterminated literal")?;
            }
            b'"' => {
                let (name, end) = quoted_name(at + 1, b'"')?;
                out.insert(name);
                at = end;
            }
            b'`' | b'[' if !postgres => {
                let close = if byte == b'[' { b']' } else { b'`' };
                let (name, end) = quoted_name(at + 1, close)?;
                out.insert(name);
                at = end;
            }
            b'$' if postgres => match dollar_quoted_end(bytes, at) {
                Some(end) => at = end.ok_or("unterminated literal")?,
                None => at += 1,
            },
            // A number and whatever is glued to it (`1e5`, `0x1f`, `1_000`).
            b'0'..=b'9' => {
                while bytes
                    .get(at)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
                {
                    at += 1;
                }
            }
            _ if starts_word(byte) => {
                let start = at;
                while bytes.get(at).copied().is_some_and(continues_word) {
                    at += 1;
                }
                let word = sql[start..at].to_lowercase();
                let quote = bytes.get(at) == Some(&b'\'');
                match word.as_str() {
                    // Prefixes glued to a literal belong to it.
                    "x" if quote => {}
                    "e" if quote && postgres => {
                        at = postgres_literal_end(bytes, at + 1, true)
                            .ok_or("unterminated literal")?;
                    }
                    "b" | "n" if quote && postgres => {}
                    "u" if postgres && matches!(bytes.get(at..at + 2), Some(b"&'" | b"&\"")) => {
                        at += 1;
                    }
                    _ => {
                        out.insert(word);
                    }
                }
            }
            b';' => {
                ended = true;
                at += 1;
            }
            _ => at += 1,
        }
    }
    Ok(out)
}
