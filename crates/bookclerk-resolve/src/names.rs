//! Reading the names a store credits: splitting a display string of several
//! names, and the notes a store appends to a name to say what the person
//! did (`Louise Maude - translator`).

use crate::kinds::CreditRole;

/// Separator between names in a flat display string, and between a name and
/// its suffix (`Martin Luther King, Jr.`).
pub const NAME_SEPARATOR: &str = ", ";

/// Name suffixes that belong to the name before them when a display string
/// is split on commas (`Martin Luther King, Jr.`).
const NAME_SUFFIXES: &[&str] = &[
    "jr", "jr.", "sr", "sr.", "ii", "iii", "iv", "phd", "ph.d.", "md", "m.d.", "esq", "esq.",
];

/// Splits a display string of contributor names into one name per entry.
///
/// Splits on `,`, `;`, `&` and the word `and`, and keeps a name suffix such
/// as `Jr.` with the name before it. A role note that joins several (`Jane
/// Doe - editor and foreword`) stays with its name too. The caller decodes
/// HTML entities first.
///
/// # Arguments
///
/// * `display` - Names as one string (`"Jane Doe, John Roe & Ann Poe"`).
///
/// # Returns
///
/// The trimmed, non-empty names in the order they appear.
#[must_use]
pub fn split_display_names(display: &str) -> Vec<String> {
    // Any run of whitespace (tabs, newlines, no-break spaces) reads as one
    // space, so the word `and` splits however the store spaced it.
    let display = display.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut names: Vec<String> = Vec::new();
    for part in display.split([',', ';', '&']) {
        for piece in split_on_and(part) {
            let piece = piece.trim();
            if piece.is_empty() {
                continue;
            }
            let is_suffix = NAME_SUFFIXES.contains(&piece.to_ascii_lowercase().as_str());
            match names.last_mut() {
                Some(previous) if is_suffix || continues_note(previous, piece) => {
                    previous.push_str(NAME_SEPARATOR);
                    previous.push_str(piece);
                }
                _ => names.push(piece.to_string()),
            }
        }
    }
    names
}

/// Whether `piece` goes on with the role note that ends `previous`, as
/// `foreword` does after `Jane Doe - editor` and `foreword)` after `Jane Doe
/// (editor`.
fn continues_note(previous: &str, piece: &str) -> bool {
    NOTE_MARKS.iter().any(|mark| {
        let Some((person, note)) = previous.split_once(mark) else {
            return false;
        };
        let close = match *mark {
            " (" => Some(')'),
            " [" => Some(']'),
            _ => None,
        };
        // A bracket that is closed has said all.
        let open = close.is_none_or(|close| !note.contains(close));
        let piece = close.map_or(piece, |close| piece.strip_suffix(close).unwrap_or(piece));
        open && !person.trim().is_empty() && read_note(note).is_some() && read_note(piece).is_some()
    })
}

/// Splits on the standalone word `and`, matched without regard to case.
fn split_on_and(part: &str) -> Vec<&str> {
    let lower = part.to_ascii_lowercase();
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut search = 0;
    while let Some(found) = lower[search..].find(" and ") {
        let at = search + found;
        pieces.push(&part[start..at]);
        start = at + " and ".len();
        search = start;
    }
    pieces.push(&part[start..]);
    pieces
}

/// What a note a store appends to a contributor's name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoleNote {
    /// The person did this.
    Role(CreditRole),
    /// The person wrote something printed beside the text (a foreword, an
    /// introduction), which no role stands for.
    Beside,
}

/// The notes stores append to names, lower-cased, with what each says.
/// English first, then the spellings of the other storefront languages.
const ROLE_NOTES: &[(&str, RoleNote)] = &[
    ("author", RoleNote::Role(CreditRole::Author)),
    ("co-author", RoleNote::Role(CreditRole::Author)),
    ("contributor", RoleNote::Role(CreditRole::Author)),
    ("narrator", RoleNote::Role(CreditRole::Narrator)),
    ("reader", RoleNote::Role(CreditRole::Narrator)),
    ("translator", RoleNote::Role(CreditRole::Translator)),
    ("translation", RoleNote::Role(CreditRole::Translator)),
    ("translated by", RoleNote::Role(CreditRole::Translator)),
    ("editor", RoleNote::Role(CreditRole::Editor)),
    ("edited by", RoleNote::Role(CreditRole::Editor)),
    ("illustrator", RoleNote::Role(CreditRole::Illustrator)),
    ("adaptor", RoleNote::Role(CreditRole::Adaptor)),
    ("adapter", RoleNote::Role(CreditRole::Adaptor)),
    ("adaptation", RoleNote::Role(CreditRole::Adaptor)),
    ("foreword", RoleNote::Beside),
    ("foreword by", RoleNote::Beside),
    ("introduction", RoleNote::Beside),
    ("introductions", RoleNote::Beside),
    ("introduction by", RoleNote::Beside),
    ("preface", RoleNote::Beside),
    ("prologue", RoleNote::Beside),
    ("epilogue", RoleNote::Beside),
    ("afterword", RoleNote::Beside),
    ("afterword by", RoleNote::Beside),
    ("übersetzer", RoleNote::Role(CreditRole::Translator)),
    ("übersetzerin", RoleNote::Role(CreditRole::Translator)),
    ("traducteur", RoleNote::Role(CreditRole::Translator)),
    ("traductrice", RoleNote::Role(CreditRole::Translator)),
    ("traductor", RoleNote::Role(CreditRole::Translator)),
    ("traductora", RoleNote::Role(CreditRole::Translator)),
    ("traduttore", RoleNote::Role(CreditRole::Translator)),
    ("traduttrice", RoleNote::Role(CreditRole::Translator)),
    ("tradutor", RoleNote::Role(CreditRole::Translator)),
    ("tradutora", RoleNote::Role(CreditRole::Translator)),
];

/// The marks that part a name from its note, tried in this order.
const NOTE_MARKS: [&str; 5] = [" - ", " \u{2013} ", " \u{2014} ", " (", " ["];

/// Reads one note, which may join several (`editor and foreword`).
///
/// # Returns
///
/// The first role it names, else [`RoleNote::Beside`]; `None` when any part
/// of it is not a known note.
fn read_note(note: &str) -> Option<RoleNote> {
    let note = note.trim().to_lowercase();
    let mut read: Option<RoleNote> = None;
    for piece in note
        .split([',', ';', '&', '/'])
        .flat_map(|part| part.split(" and "))
        .flat_map(|part| part.split(" - "))
        .map(str::trim)
    {
        let (_, says) = ROLE_NOTES.iter().find(|(text, _)| *text == piece)?;
        read = match read {
            Some(RoleNote::Role(role)) => Some(RoleNote::Role(role)),
            Some(RoleNote::Beside) | None => Some(*says),
        };
    }
    read
}

/// Splits a name from the note after it, when the note is a known one.
fn split_note(name: &str) -> Option<(&str, RoleNote)> {
    NOTE_MARKS.iter().find_map(|mark| {
        let (person, note) = name.split_once(mark)?;
        let note = match *mark {
            " (" => note.trim_end().strip_suffix(')')?,
            " [" => note.trim_end().strip_suffix(']')?,
            _ => note,
        };
        let person = person.trim();
        if person.is_empty() {
            return None;
        }
        Some((person, read_note(note)?))
    })
}

/// A contributor's name without the note a store appended to say what the
/// person did (`Louise Maude - translator`, `Jane Doe (editor)`).
///
/// # Returns
///
/// The name itself, trimmed, when nothing after it is a known note: a
/// stage name with a dash or parentheses stays whole.
#[must_use]
pub fn without_role_note(name: &str) -> &str {
    split_note(name).map_or_else(|| name.trim(), |(person, _)| person)
}

/// Reads the role notes in a listing's author and narrator credits.
///
/// Some stores list everyone behind a book as its authors and say what each
/// person did only in a note after the name. The note is dropped from the
/// name and decides the role. Whoever only wrote something beside the text,
/// such as a foreword, is not credited. When that would leave a book with
/// no author, as for an anthology that names only its editors, the people
/// the store named as its authors stay its authors.
///
/// # Arguments
///
/// * `credits` - The names with the role the store gave each, in billing
///   order. A role other than author or narrator is taken as it is.
///
/// # Returns
///
/// One entry per credit, in the same order: the name and role to keep, or
/// `None` for a person who is not credited.
#[must_use]
pub fn read_role_notes<'a>(
    credits: &[(&'a str, CreditRole)],
) -> Vec<Option<(&'a str, CreditRole)>> {
    let read: Vec<Option<(&'a str, CreditRole)>> = credits
        .iter()
        .map(|&(name, role)| {
            if !matches!(role, CreditRole::Author | CreditRole::Narrator) {
                return Some((name, role));
            }
            match split_note(name) {
                None => Some((name, role)),
                Some((person, RoleNote::Role(noted))) => Some((person, noted)),
                Some((_, RoleNote::Beside)) => None,
            }
        })
        .collect();
    let named_author = credits.iter().any(|(_, role)| *role == CreditRole::Author);
    let keeps_author = read
        .iter()
        .flatten()
        .any(|(_, role)| *role == CreditRole::Author);
    if !named_author || keeps_author {
        return read;
    }
    credits
        .iter()
        .zip(read)
        .map(|(&(name, role), read)| match role {
            CreditRole::Author => Some((without_role_note(name), role)),
            CreditRole::Narrator
            | CreditRole::Translator
            | CreditRole::Editor
            | CreditRole::Illustrator
            | CreditRole::Publisher
            | CreditRole::Host
            | CreditRole::Cast
            | CreditRole::Adaptor => read,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_note_decides_the_role_and_leaves_the_name() {
        use CreditRole::{Author, Editor, Narrator, Publisher, Translator};
        assert_eq!(
            read_role_notes(&[
                ("Leo Tolstoy", Author),
                ("Louise Maude - translator", Author),
                ("Aylmer Maude \u{2013} Translator", Author),
                ("Jane Doe (editor and foreword)", Author),
                ("Ann Poe - introduction", Author),
                ("Stephen Fry - introductions", Author),
                ("Cy Dee (translated by)", Author),
                ("Bo Li [Übersetzer]", Author),
                ("Ty Cee - narrator", Narrator),
                ("Penguin - editor", Publisher),
            ]),
            vec![
                Some(("Leo Tolstoy", Author)),
                Some(("Louise Maude", Translator)),
                Some(("Aylmer Maude", Translator)),
                Some(("Jane Doe", Editor)),
                None,
                None,
                Some(("Cy Dee", Translator)),
                Some(("Bo Li", Translator)),
                Some(("Ty Cee", Narrator)),
                Some(("Penguin - editor", Publisher)),
            ]
        );
    }

    #[test]
    fn a_name_with_an_unknown_note_stays_whole() {
        for name in [
            "Anne - Marie",
            "Prince (musician)",
            "Editor",
            " - editor",
            "Jane (editor",
            "Jane Doe - editor of Wired",
        ] {
            assert_eq!(without_role_note(name), name.trim());
            assert_eq!(
                read_role_notes(&[(name, CreditRole::Author)]),
                vec![Some((name, CreditRole::Author))]
            );
        }
    }

    #[test]
    fn a_book_that_names_only_editors_keeps_them_as_authors() {
        assert_eq!(
            read_role_notes(&[
                ("Travis Langley - editor", CreditRole::Author),
                ("Kyle Maddock - foreword", CreditRole::Author),
                ("Ray Porter", CreditRole::Narrator),
            ]),
            vec![
                Some(("Travis Langley", CreditRole::Author)),
                Some(("Kyle Maddock", CreditRole::Author)),
                Some(("Ray Porter", CreditRole::Narrator)),
            ]
        );
    }

    #[test]
    fn a_note_that_joins_several_stays_with_its_name() {
        for (display, first) in [
            (
                "Jane Doe - editor and foreword, John Roe",
                "Jane Doe - editor, foreword",
            ),
            (
                "Jane Doe (editor and foreword) & John Roe",
                "Jane Doe (editor, foreword)",
            ),
            (
                "Jane Doe [editor, translator and foreword]; John Roe",
                "Jane Doe [editor, translator, foreword]",
            ),
        ] {
            let names = split_display_names(display);
            assert_eq!(names, [first, "John Roe"], "{display}");
            let given: Vec<_> = names
                .iter()
                .map(|name| (name.as_str(), CreditRole::Author))
                .collect();
            assert_eq!(
                read_role_notes(&given),
                [
                    Some(("Jane Doe", CreditRole::Editor)),
                    Some(("John Roe", CreditRole::Author)),
                ],
                "{display}"
            );
        }
        // A person is no note, nor is a note after a bracket that closed.
        assert_eq!(
            split_display_names("Jane Doe (editor) and Ann Poe - foreword"),
            ["Jane Doe (editor)", "Ann Poe - foreword"]
        );
    }

    #[test]
    fn splits_lists_and_keeps_suffixes() {
        assert_eq!(
            split_display_names("Jane Doe, John Roe & Ann Poe and  Bo Li; Martin King, Jr."),
            vec![
                "Jane Doe",
                "John Roe",
                "Ann Poe",
                "Bo Li",
                "Martin King, Jr."
            ]
        );
        assert!(split_display_names(" , ").is_empty());
    }
}
