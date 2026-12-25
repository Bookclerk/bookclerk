//! Where a new book would be saved under the library's naming settings, for
//! the example the settings page shows beside them.

use bookclerk_acquire::{
    chapter_storage_key_with_folder, storage_key_with_contexts, NamingContext,
};
use bookclerk_config::{resolve_replacement_characters, OutputConfig, OutputFormat, PathLimits};
use serde::Serialize;

/// Where a sample book would be saved: the folders inside a storage
/// destination, then the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct OutputExample {
    /// The folders, outermost first. Empty when the naming writes none.
    #[schema(example = json!(["Jules Verne", "Extraordinary Voyages", "6 - Twenty Thousand Leagues Under the Seas"]))]
    pub folders: Vec<String>,
    /// The audio file's name; the first chapter's for a file per chapter.
    #[schema(example = "Twenty Thousand Leagues Under the Seas [7Q2MZ4] (en).m4b")]
    pub file: String,
}

/// The public-domain book the example names.
fn sample_book() -> NamingContext {
    NamingContext {
        asin: "B000000000".into(),
        title: "Twenty Thousand Leagues Under the Seas".into(),
        authors: Some("Jules Verne".into()),
        narrators: Some("Kim Alder".into()),
        series: Some("Extraordinary Voyages".into()),
        series_index: Some("6".into()),
        year_published: Some(1870),
        language: Some("en".into()),
        locale: Some("us".into()),
        content_kind: Some("book".into()),
        call_number: Some("7Q2MZ4".into()),
        ..NamingContext::default()
    }
}

/// Names the sample book with the templates, replacements and limits an
/// acquire would use. A destination's own naming settings are not applied.
///
/// # Arguments
///
/// * `output` - The library's packaging and naming settings.
///
/// # Returns
///
/// The folders and file name. A library that keeps files as the store sent
/// them is shown an `.m4b`, the usual delivery.
pub fn output_example(output: &OutputConfig) -> OutputExample {
    let book = sample_book();
    let naming = output.resolve_naming_templates();
    let rules =
        resolve_replacement_characters(&output.replacement_characters, output.path_sanitization);
    let limits = PathLimits::for_host_keys(output.max_filename_length, "");
    let extension = match output.format {
        OutputFormat::EnrichedM4b | OutputFormat::None => "m4b",
        OutputFormat::SingleMp3
        | OutputFormat::SplitMp3ByChapter
        | OutputFormat::SplitMp3BySize => "mp3",
        OutputFormat::Opus => "opus",
    };
    let key = if output.format.wants_split_by_chapter() {
        chapter_storage_key_with_folder(
            &book,
            &book,
            Some(&naming.folder),
            Some(&naming.chapter_file),
            &rules,
            1,
            "A Runaway Reef",
            extension,
            limits,
        )
    } else {
        storage_key_with_contexts(
            &book,
            &book,
            Some(&naming.folder),
            Some(&naming.file),
            extension,
            &rules,
            limits,
        )
    };
    let mut folders: Vec<String> = key.split('/').map(str::to_owned).collect();
    let file = folders.pop().unwrap_or_default();
    OutputExample { folders, file }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_config::NamingProfile;

    #[test]
    fn the_default_naming_files_by_author_and_series() {
        let example = output_example(&OutputConfig::default());
        assert_eq!(
            example.folders,
            [
                "Jules Verne",
                "Extraordinary Voyages",
                "6 - Twenty Thousand Leagues Under the Seas"
            ]
        );
        assert_eq!(
            example.file,
            "Twenty Thousand Leagues Under the Seas [7Q2MZ4] (en).m4b"
        );
    }

    #[test]
    fn each_format_names_its_own_file() {
        let named = |format| {
            output_example(&OutputConfig {
                format,
                ..OutputConfig::default()
            })
            .file
        };
        assert!(named(OutputFormat::SingleMp3).ends_with("[7Q2MZ4] (en).mp3"));
        assert!(named(OutputFormat::Opus).ends_with(".opus"));
        assert!(named(OutputFormat::None).ends_with(".m4b"));
        assert_eq!(
            named(OutputFormat::SplitMp3ByChapter),
            "1 - A Runaway Reef [7Q2MZ4] (en).mp3"
        );
    }

    #[test]
    fn templates_win_over_the_profile() {
        let example = output_example(&OutputConfig {
            naming_profile: NamingProfile::Classic,
            folder_template: Some("<first author>/<year>".into()),
            file_template: Some("<title> <call number>".into()),
            ..OutputConfig::default()
        });
        assert_eq!(example.folders, ["Jules Verne", "1870"]);
        assert_eq!(
            example.file,
            "Twenty Thousand Leagues Under the Seas 7Q2MZ4 (en).m4b"
        );
    }
}
