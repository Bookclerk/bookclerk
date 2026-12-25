//! Readers for the two EDItEUR files the crate bundles: the Thema scheme
//! (JSON) and the BISAC-to-Thema mapping (an Excel workbook).
//!
//! EDItEUR's licence asks that copies passed on to others are unmodified, so
//! `vocab/editeur/` holds both files byte for byte as EDItEUR publishes them
//! and these functions take what the matcher needs from them at run time.
//! `docs/contributing/licensing.md` says how to replace them.

use std::collections::HashMap;
use std::io::{Cursor, Read as _};

use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::Reader;
use serde::Deserialize;

use crate::vocabulary::VocabularyError;

/// EDItEUR's Thema scheme in English, unmodified.
pub(crate) const THEMA_JSON: &[u8] = include_bytes!("../vocab/editeur/20261020_Thema_v1.7_en.json");
/// EDItEUR's public BISAC-to-Thema mapping, unmodified. It holds BISAC codes
/// but none of BISAC's own headings.
pub(crate) const BISAC_THEMA_XLSX: &[u8] =
    include_bytes!("../vocab/editeur/BISAC 2025 to Thema 1.6 Mapping_Public.xlsx");

/// The most bytes read from one part of the workbook, well above the few
/// megabytes its largest part unpacks to.
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;

/// What the matcher uses of the Thema scheme.
#[derive(Debug, Default)]
pub(crate) struct ThemaTables {
    /// Each code's parent code, or `None` for a top-level code.
    pub(crate) parents: HashMap<String, Option<String>>,
    /// Each code's English heading, on one line.
    pub(crate) headings: HashMap<String, String>,
}

/// The JSON file's outer object.
#[derive(Deserialize)]
struct RawThema {
    /// The code list itself.
    #[serde(rename = "CodeList")]
    code_list: RawCodeList,
}

/// The code list, without the version fields the matcher does not use.
#[derive(Deserialize)]
struct RawCodeList {
    /// The wrapper around the codes.
    #[serde(rename = "ThemaCodes")]
    codes: RawCodes,
}

/// The object that wraps the array of codes.
#[derive(Deserialize)]
struct RawCodes {
    /// Every code, broadest first.
    #[serde(rename = "Code")]
    code: Vec<RawCode>,
}

/// One Thema code as EDItEUR writes it, without its notes and dates.
#[derive(Deserialize)]
struct RawCode {
    /// The code.
    #[serde(rename = "CodeValue")]
    value: String,
    /// The English heading.
    #[serde(rename = "CodeDescription")]
    description: String,
    /// The parent code; an empty string for a top-level code.
    #[serde(rename = "CodeParent")]
    parent: RawParent,
}

/// A parent code, which the file writes as a number when it is all digits.
#[derive(Deserialize)]
#[serde(untagged)]
enum RawParent {
    /// A code with a letter in it, or nothing.
    Text(String),
    /// The parent of a qualifier such as `1D`, whose own code is `1`.
    Number(u64),
}

/// Reads the Thema scheme.
///
/// # Arguments
///
/// * `json` - EDItEUR's English JSON download.
///
/// # Returns
///
/// Each code's parent and heading.
///
/// # Errors
///
/// [`VocabularyError::MalformedThema`] when the JSON has another shape or a
/// code is empty or listed twice.
pub(crate) fn parse_thema(json: &[u8]) -> Result<ThemaTables, VocabularyError> {
    let json = json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json);
    let raw: RawThema =
        serde_json::from_slice(json).map_err(|e| VocabularyError::MalformedThema(e.to_string()))?;
    let codes = raw.code_list.codes.code;
    let mut tables = ThemaTables {
        parents: HashMap::with_capacity(codes.len()),
        headings: HashMap::with_capacity(codes.len()),
    };
    for code in codes {
        let value = code.value.trim();
        if value.is_empty() {
            return Err(VocabularyError::MalformedThema("an empty code".to_owned()));
        }
        let parent = match code.parent {
            RawParent::Text(text) => text.trim().to_owned(),
            RawParent::Number(number) => number.to_string(),
        };
        let words: Vec<&str> = code.description.split_whitespace().collect();
        tables.headings.insert(value.to_owned(), words.join(" "));
        let parent = (!parent.is_empty()).then_some(parent);
        if tables.parents.insert(value.to_owned(), parent).is_some() {
            return Err(VocabularyError::MalformedThema(format!(
                "code {value} is listed twice"
            )));
        }
    }
    Ok(tables)
}

/// Reads the BISAC-to-Thema mapping.
///
/// The mapping can be made for an older Thema version than the bundled
/// scheme, so codes the scheme no longer has are left out.
///
/// # Arguments
///
/// * `xlsx` - EDItEUR's public mapping workbook.
/// * `thema` - The Thema scheme.
///
/// # Returns
///
/// The Thema codes for each BISAC code that maps to at least one, in the
/// workbook's order.
///
/// # Errors
///
/// [`VocabularyError::MalformedMapping`] when the file is not a workbook
/// whose first sheet has a `BISAC Code` and a `Thema Code` column.
pub(crate) fn parse_bisac(
    xlsx: &[u8],
    thema: &ThemaTables,
) -> Result<HashMap<String, Vec<String>>, VocabularyError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(xlsx)).map_err(malformed)?;
    let shared = shared_strings(&read_part(&mut archive, "xl/sharedStrings.xml")?)?;
    let sheet = read_part(&mut archive, "xl/worksheets/sheet1.xml")?;
    let mut rows = sheet_rows(&sheet, &shared)?.into_iter();
    let header = rows.next().unwrap_or_default();
    let column = |wanted: &dyn Fn(&str) -> bool| -> Vec<u32> {
        let mut found: Vec<u32> = header
            .iter()
            .filter(|(_, name)| wanted(&name.to_lowercase()))
            .map(|(&column, _)| column)
            .collect();
        found.sort_unstable();
        found
    };
    let bisac_columns = column(&|name| name == "bisac code");
    let thema_columns = column(&|name| name.starts_with("thema code"));
    let (&[bisac_column], false) = (bisac_columns.as_slice(), thema_columns.is_empty()) else {
        return Err(malformed("no BISAC Code and Thema Code columns"));
    };
    let mut out = HashMap::new();
    for row in rows {
        let Some(bisac) = row.get(&bisac_column).map(|code| code.to_uppercase()) else {
            continue;
        };
        if !is_bisac_code(&bisac) {
            continue;
        }
        let mut mapped: Vec<String> = Vec::new();
        for column in &thema_columns {
            let Some(code) = row.get(column).map(|code| code.to_uppercase()) else {
                continue;
            };
            if thema.headings.contains_key(&code) && !mapped.contains(&code) {
                mapped.push(code);
            }
        }
        if !mapped.is_empty() {
            out.insert(bisac, mapped);
        }
    }
    Ok(out)
}

/// Tells whether text has a BISAC code's shape: three capital letters and
/// six digits.
fn is_bisac_code(text: &str) -> bool {
    text.len() == 9
        && text.bytes().enumerate().all(|(at, byte)| {
            if at < 3 {
                byte.is_ascii_uppercase()
            } else {
                byte.is_ascii_digit()
            }
        })
}

/// Wraps what went wrong with the workbook.
fn malformed(why: impl ToString) -> VocabularyError {
    VocabularyError::MalformedMapping(why.to_string())
}

/// Unpacks one part of the workbook as text.
fn read_part(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
) -> Result<String, VocabularyError> {
    let part = archive.by_name(name).map_err(malformed)?;
    let mut text = String::new();
    part.take(MAX_PART_BYTES)
        .read_to_string(&mut text)
        .map_err(malformed)?;
    Ok(text)
}

/// Reads the workbook's shared strings, which cells refer to by position.
fn shared_strings(xml: &str) -> Result<Vec<String>, VocabularyError> {
    let mut reader = Reader::from_str(xml);
    let mut strings: Vec<String> = Vec::new();
    let mut in_text = false;
    loop {
        match reader.read_event().map_err(malformed)? {
            Event::Start(tag) => match tag.local_name().as_ref() {
                "si" => strings.push(String::new()),
                "t" => in_text = true,
                _ => {}
            },
            // An empty string is written as one empty element.
            Event::Empty(tag) if tag.local_name().as_ref() == "si" => strings.push(String::new()),
            Event::End(tag) if tag.local_name().as_ref() == "t" => in_text = false,
            Event::Text(text) if in_text => {
                if let Some(last) = strings.last_mut() {
                    last.push_str(&text);
                }
            }
            Event::GeneralRef(entity) if in_text => {
                if let Some(last) = strings.last_mut() {
                    last.push_str(&resolve(&entity)?);
                }
            }
            Event::Eof => return Ok(strings),
            _ => {}
        }
    }
}

/// Reads a worksheet as rows of trimmed, non-empty cells by column number.
fn sheet_rows(xml: &str, shared: &[String]) -> Result<Vec<HashMap<u32, String>>, VocabularyError> {
    let mut reader = Reader::from_str(xml);
    let mut rows: Vec<HashMap<u32, String>> = Vec::new();
    let mut cell: Option<(u32, bool)> = None;
    let mut in_value = false;
    let mut value = String::new();
    loop {
        match reader.read_event().map_err(malformed)? {
            Event::Start(tag) => match tag.local_name().as_ref() {
                "row" => rows.push(HashMap::new()),
                "c" => cell = Some(cell_place(&tag)?),
                "v" => {
                    in_value = true;
                    value.clear();
                }
                _ => {}
            },
            Event::Text(text) if in_value => value.push_str(&text),
            Event::GeneralRef(entity) if in_value => value.push_str(&resolve(&entity)?),
            Event::End(tag) if tag.local_name().as_ref() == "v" => {
                in_value = false;
                let (Some((column, is_shared)), Some(row)) = (cell, rows.last_mut()) else {
                    return Err(malformed("a value outside a cell"));
                };
                let text = if is_shared {
                    value
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|at| shared.get(at))
                        .ok_or_else(|| malformed("a cell names a missing shared string"))?
                } else {
                    &value
                };
                let text = text.trim();
                if !text.is_empty() {
                    row.insert(column, text.to_owned());
                }
            }
            Event::Eof => return Ok(rows),
            _ => {}
        }
    }
}

/// Reads a cell's column number (`A` is 1) and whether its value is the
/// position of a shared string.
fn cell_place(tag: &BytesStart<'_>) -> Result<(u32, bool), VocabularyError> {
    let mut column: u32 = 0;
    let mut is_shared = false;
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(malformed)?;
        match attribute.key.as_ref() {
            "r" => {
                for letter in attribute
                    .value
                    .bytes()
                    .take_while(|b| b.is_ascii_uppercase())
                {
                    column = column
                        .checked_mul(26)
                        .and_then(|c| c.checked_add(u32::from(letter - b'A') + 1))
                        .ok_or_else(|| malformed("a cell reference is too long"))?;
                }
            }
            "t" => is_shared = attribute.value.as_ref() == "s",
            _ => {}
        }
    }
    if column == 0 {
        return Err(malformed("a cell has no reference"));
    }
    Ok((column, is_shared))
}

/// Resolves a character reference or one of XML's five named entities.
fn resolve(entity: &BytesRef<'_>) -> Result<String, VocabularyError> {
    if let Some(character) = entity.resolve_char_ref().map_err(malformed)? {
        return Ok(character.to_string());
    }
    let name: &str = entity;
    quick_xml::escape::resolve_predefined_entity(name)
        .map(str::to_owned)
        .ok_or_else(|| malformed(format!("unknown entity {name}")))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    /// A workbook with the given shared strings and sheet rows.
    fn workbook(strings: &str, rows: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in [
            ("xl/sharedStrings.xml", format!("<sst>{strings}</sst>")),
            (
                "xl/worksheets/sheet1.xml",
                format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"),
            ),
        ] {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .expect("start a part");
            writer.write_all(body.as_bytes()).expect("write a part");
        }
        writer.finish().expect("finish the workbook").into_inner()
    }

    /// A scheme with `FM`, `FMB` and a qualifier.
    fn scheme() -> ThemaTables {
        parse_thema(
            br#"{"CodeList":{"ThemaCodes":{"Code":[
                {"CodeValue":"FM","CodeDescription":" Fantasy\t novels ","CodeParent":""},
                {"CodeValue":"FMB","CodeDescription":"Epic","CodeParent":"FM"},
                {"CodeValue":"1","CodeDescription":"Places","CodeParent":""},
                {"CodeValue":"1D","CodeDescription":"Europe","CodeParent":1}]}}}"#,
        )
        .expect("a valid scheme")
    }

    /// Header strings, then a BISAC code and two Thema codes.
    const STRINGS: &str = "<si><t>BISAC Code</t></si><si><t>Thema Code 1</t></si>\
        <si><r><t>Thema </t></r><r><t>Code&#32;2</t></r></si><si><t>FIC009000</t></si>\
        <si><t>FM</t></si><si/><si><t>Q&amp;A</t></si>";
    /// The header row over [`STRINGS`].
    const HEADER: &str = r#"<row><c r="B1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c><c r="AA1" t="s"><v>2</v></c></row>"#;

    #[test]
    fn a_scheme_keeps_parents_and_one_line_headings() {
        let thema = scheme();
        assert_eq!(thema.headings["FM"], "Fantasy novels");
        assert_eq!(thema.parents["FM"], None);
        assert_eq!(thema.parents["FMB"].as_deref(), Some("FM"));
        assert_eq!(thema.parents["1D"].as_deref(), Some("1"));
    }

    #[test]
    fn a_malformed_scheme_is_refused() {
        let code = r#"{"CodeValue":"F","CodeDescription":"Fiction","CodeParent":""}"#;
        let blank = r#"{"CodeValue":" ","CodeDescription":"Fiction","CodeParent":""}"#;
        for codes in [format!("{code},{code}"), blank.to_owned(), "3".to_owned()] {
            let json = format!(r#"{{"CodeList":{{"ThemaCodes":{{"Code":[{codes}]}}}}}}"#);
            assert!(
                matches!(
                    parse_thema(json.as_bytes()),
                    Err(VocabularyError::MalformedThema(_))
                ),
                "{codes}"
            );
        }
    }

    #[test]
    fn a_mapping_keeps_known_codes_once_in_order() {
        let rows = format!(
            r#"{HEADER}<row><c r="B2" t="s"><v>3</v></c><c r="C2" t="str"><v> fmb </v></c><c r="AA2" t="s"><v>4</v></c></row>
            <row><c r="B3"><v>FIC009010</v></c><c r="C3"><v>FM</v></c><c r="AA3"><v>FM</v></c></row>
            <row><c r="B4"><v>FIC009020</v></c><c r="C4"><v>GONE</v></c><c r="AA4" t="s"><v>5</v></c></row>
            <row><c r="B5"><v>Q&amp;A</v></c><c r="C5"><v>FM</v></c></row><row><c r="C6"><v>FM</v></c></row>"#
        );
        let mapping = parse_bisac(&workbook(STRINGS, &rows), &scheme()).expect("a valid mapping");
        assert_eq!(mapping.len(), 2);
        assert_eq!(mapping["FIC009000"], ["FMB", "FM"]);
        assert_eq!(mapping["FIC009010"], ["FM"]);
    }

    #[test]
    fn a_malformed_mapping_is_refused() {
        let missing_string = format!(r#"{HEADER}<row><c r="B2" t="s"><v>99</v></c></row>"#);
        let no_reference = format!(r#"{HEADER}<row><c><v>FM</v></c></row>"#);
        let long_reference = format!(r#"{HEADER}<row><c r="ZZZZZZZZ1"><v>FM</v></c></row>"#);
        let entity = format!(r#"{HEADER}<row><c r="B2"><v>&nope;</v></c></row>"#);
        for rows in [
            "",
            r#"<row><c r="A1"><v>BISAC Code</v></c></row>"#,
            "<v>3</v>",
            "<row></c>",
            &missing_string,
            &no_reference,
            &long_reference,
            &entity,
        ] {
            assert!(
                matches!(
                    parse_bisac(&workbook(STRINGS, rows), &scheme()),
                    Err(VocabularyError::MalformedMapping(_))
                ),
                "{rows}"
            );
        }
        assert!(matches!(
            parse_bisac(b"not a workbook", &scheme()),
            Err(VocabularyError::MalformedMapping(_))
        ));
    }
}
