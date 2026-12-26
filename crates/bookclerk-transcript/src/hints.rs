//! The hints a speech-to-text run of a book carries.
//!
//! A speech model writes the names in a book right more often when it is
//! told them. The job gives the edition's title, series, authors and
//! narrators, in that order, as plain lines the host's run check accepts.

use bookclerk_plugin_abi::{MAX_AI_SPEECH_HINTS, MAX_AI_SPEECH_HINT_BYTES};

/// One line of at most `max` bytes from `text`: white space runs become
/// one space, control characters are dropped, and a cut falls between
/// characters.
fn plain_line(text: &str, max: usize) -> String {
    let mut line = String::new();
    for word in text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
    {
        let space = usize::from(!line.is_empty());
        if line.len() + space + word.len() > max {
            if line.is_empty() {
                // One word longer than a hint: as much of it as fits.
                let mut end = max.min(word.len());
                while !word.is_char_boundary(end) {
                    end -= 1;
                }
                line.push_str(word.get(..end).unwrap_or_default());
            }
            break;
        }
        if space == 1 {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

/// The hints for a book.
///
/// # Arguments
///
/// * `names` - The title, then the series, the authors and the narrators,
///   as the library holds them.
///
/// # Returns
///
/// At most 64 hints of at most 128 bytes each, in the order given, none
/// empty and none said twice (whatever its capitals).
#[must_use]
pub fn hints<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let max_hints = usize::try_from(MAX_AI_SPEECH_HINTS).unwrap_or(usize::MAX);
    let max_bytes = usize::try_from(MAX_AI_SPEECH_HINT_BYTES).unwrap_or(usize::MAX);
    let mut hints: Vec<String> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        if hints.len() == max_hints {
            break;
        }
        let line = plain_line(name, max_bytes);
        if !line.is_empty() && seen.insert(line.to_lowercase()) {
            hints.push(line);
        }
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_plain_lines_in_order() {
        assert_eq!(
            hints([
                "Pride  and\tPrejudice",
                "",
                "Jane Austen",
                "  ",
                "jane austen",
                "Rosamund\nPike\u{7}"
            ]),
            vec!["Pride and Prejudice", "Jane Austen", "Rosamund Pike"]
        );
        assert!(hints([]).is_empty());
    }

    #[test]
    fn a_long_name_is_cut_between_words_or_characters() {
        let long = "word ".repeat(40);
        let cut = &hints([long.as_str()])[0];
        assert_eq!(cut.len(), 124);
        assert!(cut.ends_with("word"));
        // One word of 100 two-byte letters: 64 of them fit.
        let word = "é".repeat(100);
        assert_eq!(hints([word.as_str()])[0], "é".repeat(64));
        // A cut never lands inside a character.
        let odd = format!("a{}", "é".repeat(100));
        assert_eq!(hints([odd.as_str()])[0].len(), 127);
    }

    #[test]
    fn at_most_sixty_four_hints_are_given() {
        let names: Vec<String> = (0..100).map(|n| format!("Name {n}")).collect();
        let given = hints(names.iter().map(String::as_str));
        assert_eq!(given.len(), 64);
        assert_eq!(given[63], "Name 63");
    }
}
