//! An ebook of an audiobook, from its transcript.
//!
//! [`sections`] lays the text of a copy's transcript out as the chapters
//! the audiobook plays, each a run of paragraphs, and [`to_epub`] writes
//! them as an EPUB 3 file any reading app opens. The book holds text
//! alone: no audio, no cover, nothing fetched when it is opened.
//!
//! The text is what a speech model heard, so it is written out as
//! untrusted: every character is escaped, characters XML forbids are
//! dropped, and a language tag is used only when it is shaped like one.
//!
//! A paragraph ends where the narrator pauses after a sentence, which is
//! where a printed page most often starts a new one; a paragraph that
//! runs long ends at its next sentence, and one with no sentence end at
//! all is cut at [`PARAGRAPH_MOST_CHARS`].

use std::io::Write as _;

use crate::file::Transcript;

/// Names the rules below: raised whenever the same transcript would be
/// written as another book, so a caller holding one made by older rules
/// reads it again.
pub const FORMAT: u32 = 1;

/// A silence after a sentence, in milliseconds, from which the next word
/// starts a new paragraph.
pub const PARAGRAPH_PAUSE_MS: u64 = 1_200;

/// Characters after which a paragraph ends at its next sentence end.
pub const PARAGRAPH_CHARS: usize = 1_200;

/// Most characters in one paragraph: one that reaches it ends there,
/// sentence or not.
pub const PARAGRAPH_MOST_CHARS: usize = 4_000;

/// Where a chapter of the audiobook starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    /// The chapter's title.
    pub title: String,
    /// Its start, in milliseconds on the copy's timeline.
    pub start_ms: u64,
}

/// One chapter of the ebook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The chapter's title.
    pub title: String,
    /// Its paragraphs in reading order; empty for a chapter nothing is
    /// said in.
    pub paragraphs: Vec<String>,
}

/// What an ebook says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Book<'a> {
    /// A lasting name of this book among all books, as a URN or URL:
    /// reading apps keep a reader's place under it.
    pub identifier: &'a str,
    /// The book's title.
    pub title: &'a str,
    /// Its authors, in the order they are credited.
    pub authors: &'a [String],
    /// The language of the text as a BCP 47 tag (`en`, `pt-BR`); anything
    /// else is written as `und`.
    pub language: Option<&'a str>,
    /// When the text was made, as `YYYY-MM-DDThh:mm:ssZ`; anything else
    /// is written as the first second of 1970.
    pub modified: &'a str,
}

/// Why an ebook could not be written.
#[derive(Debug, thiserror::Error)]
pub enum EbookError {
    /// The archive writer refused a file; the message is its own.
    #[error("the ebook could not be written: {0}")]
    Archive(String),
}

/// Whether `word` ends a sentence.
fn ends_sentence(word: &str) -> bool {
    word.trim_end_matches(['"', '\'', ')', '”', '’', '»'])
        .ends_with(['.', '!', '?', '…'])
}

/// Whether XML 1.0 can carry `c` and a page shows it: not a control
/// character and not one of the two code points that are no character.
fn writable(c: char) -> bool {
    !c.is_control() && !matches!(c, '\u{fffe}' | '\u{ffff}')
}

/// The words of `transcript` with when each is said on the copy's
/// timeline, for a file that starts at `offset_ms` of it: the model's
/// times where a stretch has them, otherwise its stretch's.
fn words(offset_ms: u64, transcript: &Transcript) -> impl Iterator<Item = (&str, u64, u64)> {
    transcript.stretches.iter().flat_map(move |stretch| {
        let at = move |ms: u64| offset_ms.saturating_add(ms);
        let timed = stretch
            .words
            .iter()
            .map(move |word| (word.0.as_str(), at(word.1), at(word.2.max(word.1))));
        let untimed = stretch
            .text
            .split_whitespace()
            .filter(|_| stretch.words.is_empty())
            .map(move |word| {
                (
                    word,
                    at(stretch.start_ms),
                    at(stretch.end_ms.max(stretch.start_ms)),
                )
            });
        timed.chain(untimed)
    })
}

/// Lays a copy's transcript out as the chapters of a book.
///
/// # Arguments
///
/// * `files` - The transcript of each audio file of the copy in play
///   order, with where the file starts on the copy's timeline in
///   milliseconds.
/// * `chapters` - The copy's chapters in play order. Words said before
///   the first one starts belong to it.
/// * `title` - The title of the one section a copy without chapters is
///   written as.
///
/// # Returns
///
/// One section per chapter, in order, each word of the transcript in
/// exactly one paragraph and in the order it was said. Characters a page
/// cannot show (control characters) are left out, and a word of nothing
/// else with them.
#[must_use]
pub fn sections(files: &[(u64, Transcript)], chapters: &[Chapter], title: &str) -> Vec<Section> {
    let mut sections: Vec<Section> = if chapters.is_empty() {
        vec![Section {
            title: title.to_owned(),
            paragraphs: Vec::new(),
        }]
    } else {
        chapters
            .iter()
            .map(|chapter| Section {
                title: chapter.title.clone(),
                paragraphs: Vec::new(),
            })
            .collect()
    };
    let mut current = 0;
    let mut paragraph = String::new();
    let mut length = 0_usize;
    // When the last word ended, and whether it ended a sentence.
    let mut last: Option<(u64, bool)> = None;
    for (offset_ms, transcript) in files {
        for (word, start_ms, end_ms) in words(*offset_ms, transcript) {
            // What a page cannot show is not part of the book.
            let word: String = word.chars().filter(|c| writable(*c)).collect();
            let word = word.trim();
            if word.is_empty() {
                continue;
            }
            let mut chapter = current;
            while chapters
                .get(chapter + 1)
                .is_some_and(|next| next.start_ms <= start_ms)
            {
                chapter += 1;
            }
            let ends = last.is_some_and(|(ended_ms, sentence)| {
                length >= PARAGRAPH_MOST_CHARS
                    || (sentence
                        && (length >= PARAGRAPH_CHARS
                            || start_ms.saturating_sub(ended_ms) >= PARAGRAPH_PAUSE_MS))
            });
            if (ends || chapter != current) && !paragraph.is_empty() {
                if let Some(section) = sections.get_mut(current) {
                    section.paragraphs.push(std::mem::take(&mut paragraph));
                }
                length = 0;
            }
            current = chapter;
            if !paragraph.is_empty() {
                paragraph.push(' ');
                length += 1;
            }
            paragraph.push_str(word);
            length += word.chars().count();
            last = Some((end_ms, ends_sentence(word)));
        }
    }
    if !paragraph.is_empty() {
        if let Some(section) = sections.get_mut(current) {
            section.paragraphs.push(paragraph);
        }
    }
    sections
}

/// `text` as XML character data: markup characters escaped, and the
/// characters XML 1.0 has no way to write left out.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if writable(c) => out.push(c),
            _ => {}
        }
    }
    out
}

/// `language` when it is shaped like a BCP 47 tag, else `und`.
fn language_tag(language: Option<&str>) -> &str {
    language
        .filter(|tag| {
            (2..=35).contains(&tag.len())
                && tag.split('-').all(|part| {
                    (1..=8).contains(&part.len())
                        && part.bytes().all(|byte| byte.is_ascii_alphanumeric())
                })
        })
        .unwrap_or("und")
}

/// `modified` when it is `YYYY-MM-DDThh:mm:ssZ`, else the first second
/// of 1970: the one form EPUB reads a modification time in.
fn modified_stamp(modified: &str) -> &str {
    let shaped = modified.len() == 20
        && modified.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            10 => byte == b'T',
            13 | 16 => byte == b':',
            19 => byte == b'Z',
            _ => byte.is_ascii_digit(),
        });
    if shaped {
        modified
    } else {
        "1970-01-01T00:00:00Z"
    }
}

/// The name of the file section `index` is written to.
fn section_file(index: usize) -> String {
    format!("section-{:04}.xhtml", index + 1)
}

/// The style sheet of the book: only what makes paragraphs read as
/// prose; everything else is the reading app's.
const STYLE: &str = "h1 { text-align: center; margin: 2em 0 1.5em; }\n\
p { margin: 0; text-indent: 1.5em; }\n\
p:first-of-type { text-indent: 0; }\n";

/// The container file, which says where the package file is.
const CONTAINER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n\
<rootfiles>\n\
<rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/>\n\
</rootfiles>\n\
</container>\n";

/// The files of the book in the order they are archived, without the
/// `mimetype` entry: each one's path in the archive and its text.
///
/// # Arguments
///
/// * `book` - What the book says about itself.
/// * `sections` - Its chapters ([`sections`]).
#[must_use]
pub fn documents(book: &Book<'_>, sections: &[Section]) -> Vec<(String, String)> {
    let language = language_tag(book.language);
    let title = escape(book.title);
    let mut files = vec![("META-INF/container.xml".to_owned(), CONTAINER.to_owned())];

    let mut package = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"id\" xml:lang=\"{language}\">\n\
<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n\
<dc:identifier id=\"id\">{}</dc:identifier>\n\
<dc:title>{title}</dc:title>\n\
<dc:language>{language}</dc:language>\n",
        escape(book.identifier),
    );
    for author in book.authors {
        package.push_str(&format!("<dc:creator>{}</dc:creator>\n", escape(author)));
    }
    package.push_str(&format!(
        "<meta property=\"dcterms:modified\">{}</meta>\n\
</metadata>\n\
<manifest>\n\
<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n\
<item id=\"style\" href=\"style.css\" media-type=\"text/css\"/>\n",
        modified_stamp(book.modified),
    ));
    for index in 0..sections.len() {
        package.push_str(&format!(
            "<item id=\"s{}\" href=\"{}\" media-type=\"application/xhtml+xml\"/>\n",
            index + 1,
            section_file(index),
        ));
    }
    package.push_str("</manifest>\n<spine>\n");
    for index in 0..sections.len() {
        package.push_str(&format!("<itemref idref=\"s{}\"/>\n", index + 1));
    }
    package.push_str("</spine>\n</package>\n");
    files.push(("OEBPS/content.opf".to_owned(), package));

    let head = |heading: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE html>\n\
<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{language}\" xml:lang=\"{language}\">\n\
<head>\n\
<meta charset=\"utf-8\"/>\n\
<title>{heading}</title>\n\
<link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>\n\
</head>\n\
<body>\n"
        )
    };
    let mut nav = head(&title);
    nav.push_str(&format!(
        "<nav epub:type=\"toc\">\n<h1>{title}</h1>\n<ol>\n"
    ));
    for (index, section) in sections.iter().enumerate() {
        nav.push_str(&format!(
            "<li><a href=\"{}\">{}</a></li>\n",
            section_file(index),
            escape(&section.title),
        ));
    }
    nav.push_str("</ol>\n</nav>\n</body>\n</html>\n");
    files.push(("OEBPS/nav.xhtml".to_owned(), nav));
    files.push(("OEBPS/style.css".to_owned(), STYLE.to_owned()));

    for (index, section) in sections.iter().enumerate() {
        let heading = escape(&section.title);
        let mut page = head(&heading);
        page.push_str(&format!("<h1>{heading}</h1>\n"));
        for paragraph in &section.paragraphs {
            page.push_str(&format!("<p>{}</p>\n", escape(paragraph)));
        }
        page.push_str("</body>\n</html>\n");
        files.push((format!("OEBPS/{}", section_file(index)), page));
    }
    files
}

/// Writes a book as an EPUB 3 file.
///
/// The same book is the same bytes: nothing of the moment it is written
/// goes in.
///
/// # Arguments
///
/// * `book` - What the book says about itself.
/// * `sections` - Its chapters ([`sections`]); at least one.
///
/// # Errors
///
/// [`EbookError::Archive`] when the archive writer refuses a file, which
/// a book of fewer than 65,535 chapters and under 4 GiB of text is not.
pub fn to_epub(book: &Book<'_>, sections: &[Section]) -> Result<Vec<u8>, EbookError> {
    let archive = |err: zip::result::ZipError| EbookError::Archive(err.to_string());
    let io = |err: std::io::Error| EbookError::Archive(err.to_string());
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stamp = zip::DateTime::default();
    // A reading app tells an EPUB by its first entry: `mimetype`, stored
    // as it is.
    let stored = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(stamp);
    let packed = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(stamp);
    zip.start_file("mimetype", stored).map_err(archive)?;
    zip.write_all(b"application/epub+zip").map_err(io)?;
    for (path, text) in documents(book, sections) {
        zip.start_file(path, packed).map_err(archive)?;
        zip.write_all(text.as_bytes()).map_err(io)?;
    }
    Ok(zip.finish().map_err(archive)?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;
    use crate::file::{Header, Stretch, Word, FORMAT as FILE_FORMAT};
    use crate::plan::Mode;

    /// A transcript of `stretches`, listened to whole.
    fn transcript(stretches: Vec<Stretch>) -> Transcript {
        Transcript {
            header: Header {
                transcript: FILE_FORMAT,
                model: "@speech/tiny".into(),
                revision: "r1".into(),
                mode: Mode::Full,
                duration_ms: 600_000,
                language: Some("en".into()),
                word_times: stretches.iter().any(|stretch| !stretch.words.is_empty()),
                covered: vec![(0, 600_000)],
            },
            stretches,
        }
    }

    /// A stretch of `text` from `start_ms` to `end_ms` without word
    /// times.
    fn stretch(start_ms: u64, end_ms: u64, text: &str) -> Stretch {
        Stretch {
            start_ms,
            end_ms,
            text: text.into(),
            confidence: None,
            words: Vec::new(),
        }
    }

    /// A stretch of `words`, each `(word, start, end)`.
    fn worded(words: &[(&str, u64, u64)]) -> Stretch {
        Stretch {
            start_ms: words.first().map_or(0, |word| word.1),
            end_ms: words.last().map_or(0, |word| word.2),
            text: words
                .iter()
                .map(|word| word.0)
                .collect::<Vec<_>>()
                .join(" "),
            confidence: None,
            words: words
                .iter()
                .map(|(word, start, end)| Word((*word).into(), *start, *end))
                .collect(),
        }
    }

    /// Chapters titled and started as `starts` say.
    fn chapters(starts: &[(&str, u64)]) -> Vec<Chapter> {
        starts
            .iter()
            .map(|(title, start_ms)| Chapter {
                title: (*title).into(),
                start_ms: *start_ms,
            })
            .collect()
    }

    /// A book called "Emma" by one author.
    fn book(authors: &[String]) -> Book<'_> {
        Book {
            identifier: "urn:uuid:5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d",
            title: "Emma",
            authors,
            language: Some("en"),
            modified: "2026-12-28T10:00:00Z",
        }
    }

    #[test]
    fn a_pause_after_a_sentence_starts_a_paragraph() {
        let file = transcript(vec![worded(&[
            ("She", 0, 200),
            ("left.", 200, 600),
            // A pause inside a sentence is a breath, not a paragraph.
            ("He,", 2_000, 2_300),
            ("though,", 4_000, 4_400),
            ("stayed.", 4_400, 5_000),
            // Too short a pause.
            ("Why?", 5_500, 5_900),
            ("Nobody", 7_100, 7_500),
            ("knew.", 7_500, 8_000),
        ])]);
        let sections = sections(&[(0, file)], &[], "Emma");
        assert_eq!(
            sections,
            vec![Section {
                title: "Emma".into(),
                paragraphs: vec![
                    "She left.".into(),
                    "He, though, stayed. Why?".into(),
                    "Nobody knew.".into(),
                ],
            }]
        );
    }

    #[test]
    fn words_go_to_the_chapter_they_are_said_in() {
        let first = transcript(vec![
            stretch(0, 5_000, "Before the first chapter."),
            stretch(20_000, 25_000, "  In one. "),
        ]);
        let second = transcript(vec![worded(&[
            ("Still", 0, 400),
            ("one", 400, 800),
            ("two", 30_000, 30_400),
            ("now.", 30_400, 31_000),
        ])]);
        let sections = sections(
            &[(0, first), (60_000, second)],
            &chapters(&[
                ("One", 10_000),
                ("Music", 80_000),
                ("Two", 90_000),
                ("Credits", 500_000),
            ]),
            "unused",
        );
        let said: Vec<(&str, Vec<&str>)> = sections
            .iter()
            .map(|section| {
                (
                    section.title.as_str(),
                    section.paragraphs.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(
            said,
            vec![
                (
                    "One",
                    vec!["Before the first chapter.", "In one.", "Still one"]
                ),
                ("Music", vec![]),
                ("Two", vec!["two now."]),
                ("Credits", vec![]),
            ]
        );
    }

    #[test]
    fn a_long_paragraph_ends_at_a_sentence_or_at_the_most() {
        // Sentences of 20 characters with their space, without pauses.
        let sentence = "aaaa bbbb cccc dddd.";
        let text = vec![sentence; 100].join(" ");
        let sections_of =
            |text: &str| sections(&[(0, transcript(vec![stretch(0, 1, text)]))], &[], "t");
        let paragraphs = &sections_of(&text)[0].paragraphs;
        assert_eq!(paragraphs.len(), 2);
        // 58 sentences reach 1,200 characters; the paragraph ends there.
        assert_eq!(paragraphs[0].chars().count(), 58 * 21 - 1);
        assert_eq!(paragraphs.join(" "), text);

        // No sentence ends at all: cut at the most.
        let text = vec!["aaaa"; 2_000].join(" ");
        let paragraphs = &sections_of(&text)[0].paragraphs;
        assert_eq!(paragraphs.len(), 3);
        assert!(paragraphs
            .iter()
            .all(|paragraph| paragraph.chars().count() <= PARAGRAPH_MOST_CHARS + 4));
        assert_eq!(paragraphs.join(" "), text);
    }

    #[test]
    fn nothing_said_is_a_book_of_empty_chapters() {
        assert_eq!(
            sections(&[], &[], "Emma"),
            vec![Section {
                title: "Emma".into(),
                paragraphs: vec![],
            }]
        );
        assert_eq!(
            sections(&[(0, transcript(vec![]))], &chapters(&[("One", 0)]), "Emma")[0].paragraphs,
            Vec::<String>::new()
        );
    }

    #[test]
    fn what_was_heard_is_written_as_text_and_never_as_markup() {
        let authors = vec!["A & B".to_owned(), "C".to_owned()];
        let sections = vec![Section {
            title: "<One> \"1\"".into(),
            paragraphs: vec!["a <b> & 'c'\u{0}\u{8}\tend\u{ffff}".into()],
        }];
        let mut book = book(&authors);
        book.title = "Em<ma";
        book.identifier = "urn:x:<1>";
        let files = documents(&book, &sections);
        let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "META-INF/container.xml",
                "OEBPS/content.opf",
                "OEBPS/nav.xhtml",
                "OEBPS/style.css",
                "OEBPS/section-0001.xhtml",
            ]
        );
        let package = &files[1].1;
        assert!(package.contains("<dc:identifier id=\"id\">urn:x:&lt;1&gt;</dc:identifier>"));
        assert!(package.contains("<dc:title>Em&lt;ma</dc:title>"));
        assert!(package.contains("<dc:creator>A &amp; B</dc:creator>\n<dc:creator>C</dc:creator>"));
        assert!(package.contains("<dc:language>en</dc:language>"));
        assert!(package.contains("<meta property=\"dcterms:modified\">2026-12-28T10:00:00Z</meta>"));
        assert!(package.contains("<itemref idref=\"s1\"/>"));
        let nav = &files[2].1;
        assert!(
            nav.contains("<li><a href=\"section-0001.xhtml\">&lt;One&gt; &quot;1&quot;</a></li>")
        );
        let page = &files[4].1;
        assert!(page.contains("<h1>&lt;One&gt; &quot;1&quot;</h1>"));
        assert!(page.contains("<p>a &lt;b&gt; &amp; &#39;c&#39; end</p>"));
    }

    #[test]
    fn a_language_or_time_of_another_shape_is_not_written() {
        for (given, written) in [
            (Some("pt-BR"), "pt-BR"),
            (Some("zh-Hant-TW"), "zh-Hant-TW"),
            (Some("e"), "und"),
            (Some("en\" x=\""), "und"),
            (Some("en--US"), "und"),
            (Some("abcdefghi"), "und"),
            (None, "und"),
        ] {
            assert_eq!(language_tag(given), written, "{given:?}");
        }
        assert_eq!(
            modified_stamp("2026-12-28T10:00:00Z"),
            "2026-12-28T10:00:00Z"
        );
        for other in [
            "",
            "2026-12-28T10:00:00+01",
            "2026-12-28 10:00:00Z",
            "<26-12-28T10:00:00Z",
        ] {
            assert_eq!(modified_stamp(other), "1970-01-01T00:00:00Z", "{other}");
        }
    }

    #[test]
    fn the_file_is_an_epub_a_reading_app_opens() {
        let authors = vec!["Jane Austen".to_owned()];
        let sections = sections(
            &[(
                0,
                transcript(vec![stretch(0, 5_000, "Emma Woodhouse, handsome.")]),
            )],
            &chapters(&[("Volume I", 0)]),
            "Emma",
        );
        let bytes = to_epub(&book(&authors), &sections).expect("an ebook");
        assert_eq!(
            to_epub(&book(&authors), &sections).expect("again"),
            bytes,
            "the same book is the same bytes"
        );
        // The first entry is `mimetype`, stored, with no extra field: its
        // name is at byte 30 and its content at byte 38.
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert_eq!(&bytes[8..10], [0, 0], "stored");
        assert_eq!(&bytes[28..30], [0, 0], "no extra field");
        assert_eq!(&bytes[30..58], b"mimetypeapplication/epub+zip");

        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
        let names: Vec<String> = (0..archive.len())
            .map(|at| {
                archive
                    .by_index(at)
                    .expect("an entry")
                    .name()
                    .expect("a name")
                    .into_owned()
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "mimetype",
                "META-INF/container.xml",
                "OEBPS/content.opf",
                "OEBPS/nav.xhtml",
                "OEBPS/style.css",
                "OEBPS/section-0001.xhtml",
            ]
        );
        let mut page = String::new();
        archive
            .by_name("OEBPS/section-0001.xhtml")
            .expect("the chapter")
            .read_to_string(&mut page)
            .expect("text");
        assert!(page.contains("<h1>Volume I</h1>\n<p>Emma Woodhouse, handsome.</p>"));
    }
}
