//! Storage key naming: profile defaults + classic Libation-style templates.
//!
//! Template evaluation is delegated to [`bookclerk_naming`] (Libation
//! NamingTemplate / tag-template engine parity). [`NamingContext`] is the
//! acquire-facing input; it is converted into a [`bookclerk_naming::BookContext`]
//! internally.
//!
//! When folder/file templates are `None`, the active
//! [`bookclerk_config::NamingProfile`] defaults apply (Audiobookshelf unless
//! callers pass explicit templates).

use bookclerk_config::{
    enforce_storage_key_limits_keeping, NamingProfile, PathLimits, ReplacementRule,
    ResolvedNamingTemplates,
};
use bookclerk_naming::{BookContext, ChapterContext, ContentKind, Contributor, Series};

/// Resolve optional template overrides against a naming profile.
#[must_use]
pub fn resolve_templates(
    profile: NamingProfile,
    folder_template: Option<&str>,
    file_template: Option<&str>,
    chapter_file_template: Option<&str>,
) -> ResolvedNamingTemplates {
    ResolvedNamingTemplates::resolve(
        profile,
        folder_template,
        file_template,
        chapter_file_template,
    )
}

/// Folder/file/chapter templates from the default naming profile (no overrides).
fn profile_defaults() -> ResolvedNamingTemplates {
    resolve_templates(NamingProfile::default(), None, None, None)
}

/// Metadata available to naming templates.
#[derive(Debug, Clone, Default)]
pub struct NamingContext {
    /// Primary product id (Audible ASIN, ISBN, …) for this job.
    pub asin: String,
    /// Display title used for naming and metadata.
    pub title: String,
    /// Optional subtitle substituted into naming templates.
    pub subtitle: Option<String>,
    /// Author list for naming templates and tags.
    pub authors: Option<String>,
    /// Narrator list for naming templates and tags.
    pub narrators: Option<String>,
    /// Series name for naming templates, when present.
    pub series: Option<String>,
    /// Series position string for naming templates, when present.
    pub series_index: Option<String>,
    /// Podcast parent / series ASIN for `SavePodcastsToParentFolder`.
    pub series_asin: Option<String>,
    /// Publication year for `<year>` (from `published_at` when known).
    pub year_published: Option<i32>,
    /// Store account id that owns this title.
    pub account_id: Option<String>,
    /// Operator-facing account label for `<account nickname>` templates.
    pub account_nickname: Option<String>,
    /// Marketplace / locale code for naming templates.
    pub locale: Option<String>,
    /// Content language code for naming templates.
    pub language: Option<String>,
    /// Publisher name for naming templates, when known.
    pub publisher: Option<String>,
    /// Category / genre path list for naming templates.
    pub categories: Option<String>,
    /// Runtime in minutes for naming templates, when known.
    pub length_minutes: Option<i64>,
    /// Audio bitrate label substituted into naming templates, when known.
    pub bitrate: Option<i64>,
    /// Audio sample rate in Hz for naming templates, when known.
    pub samplerate: Option<i64>,
    /// Channel count for naming templates, when known.
    pub channels: Option<i64>,
    /// Audio codec label for naming templates, when known.
    pub codec: Option<String>,
    /// Whether the edition is abridged (template boolean).
    pub is_abridged: bool,
    /// Title kind (`book`, `episode`, …) for naming templates.
    pub content_kind: Option<String>,
    /// The edition's short Bookclerk id for `<call number>`; `None` for a
    /// title with no edition, which then names by its product id.
    pub call_number: Option<String>,
    /// Chapter-specific: 1-based index.
    pub chapter_number: Option<u32>,
    /// Total chapter count when naming a split chapter file.
    pub chapter_count: Option<u32>,
    /// Chapter title when naming a split chapter file.
    pub chapter_title: Option<String>,
}

/// Split a comma-joined display string (e.g. `"Jane Doe, John Smith"`) into
/// individual contributor names.
fn split_names(joined: Option<&str>) -> Vec<Contributor> {
    joined
        .into_iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|name| Contributor::new(name, None))
        .collect()
}

/// Maps a store `item_kind` string to book / episode / podcast-parent for templates.
fn map_content_kind(kind: Option<&str>) -> ContentKind {
    match kind.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("episode") => ContentKind::Episode,
        // audible-rs `item_kind` returns "podcast" for show parents.
        Some("podcast" | "parent" | "podcastparent" | "podcast_parent" | "season") => {
            ContentKind::PodcastParent
        }
        _ => ContentKind::Book,
    }
}

/// Convert the acquire-facing [`NamingContext`] into a naming-engine
/// [`BookContext`].
fn to_book_context(ctx: &NamingContext) -> BookContext {
    let series = vec![Series::new(
        ctx.series.clone().unwrap_or_default(),
        // Classic clears series order on podcast parents.
        if map_content_kind(ctx.content_kind.as_deref()) == ContentKind::PodcastParent {
            None
        } else {
            ctx.series_index.clone().filter(|s| !s.is_empty())
        },
        ctx.series_asin.clone(),
    )]
    .into_iter()
    .filter(|s| !s.name.is_empty() || s.id.is_some())
    .collect();

    BookContext {
        isbn: ctx.asin.clone(),
        call_number: ctx.call_number.clone().unwrap_or_else(|| ctx.asin.clone()),
        // Audible title (no subtitle) — drives `<audible title>` / `<title short>`.
        title: Some(ctx.title.clone()),
        subtitle: ctx.subtitle.clone(),
        // Full title with subtitle for `<title>` (e.g. file basename).
        title_with_subtitle: Some(match ctx.subtitle.as_deref() {
            Some(sub) if !sub.trim().is_empty() => format!("{}: {sub}", ctx.title),
            _ => ctx.title.clone(),
        }),
        authors: split_names(ctx.authors.as_deref()),
        narrators: split_names(ctx.narrators.as_deref()),
        series,
        tags: Vec::new(),
        account: ctx.account_id.clone(),
        account_nickname: ctx.account_nickname.clone(),
        locale: ctx.locale.clone(),
        language: ctx.language.clone(),
        year_published: ctx.year_published,
        publisher: ctx.publisher.clone(),
        categories: ctx
            .categories
            .as_deref()
            .map(|c| {
                c.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        length_minutes: ctx.length_minutes.map(|m| m as f64),
        bitrate: ctx.bitrate,
        samplerate: ctx.samplerate,
        channels: ctx.channels,
        codec: ctx.codec.clone(),
        is_abridged: ctx.is_abridged,
        content_kind: map_content_kind(ctx.content_kind.as_deref()),
        ..Default::default()
    }
}

/// Build a [`ChapterContext`] when the naming context describes a chapter.
fn to_chapter_context(ctx: &NamingContext) -> Option<ChapterContext> {
    let chapter_number = ctx.chapter_number?;
    Some(ChapterContext {
        chapter_number,
        chapter_count: ctx.chapter_count.unwrap_or(0),
        chapter_title: ctx.chapter_title.clone(),
        file_date: None,
    })
}

/// Rules to apply. Empty means no character replacement (callers should pass
/// already-resolved rules from [`bookclerk_config::resolve_replacement_characters`]).
fn effective_rules(rules: &[ReplacementRule]) -> std::borrow::Cow<'_, [ReplacementRule]> {
    std::borrow::Cow::Borrowed(rules)
}

/// Final filesystem hardening applied on top of the naming engine's output:
/// strip control characters and trim leading / trailing dots and spaces.
fn harden_segment(segment: &str) -> String {
    let cleaned: String = segment.chars().filter(|c| !c.is_control()).collect();
    cleaned.trim().trim_matches('.').trim().to_string()
}

/// Build a relative storage key for a acquired title using the default
/// [`NamingProfile`] (Audiobookshelf).
///
/// Uses POSIX separator rules for creation. Reconcile probes this layout with
/// wildcard sanitization so historical Windows/S3 keys still match.
#[must_use]
pub fn default_storage_key(authors: Option<&str>, title: &str, asin: &str, ext: &str) -> String {
    storage_key_with_rules(
        &NamingContext {
            asin: asin.to_string(),
            title: title.to_string(),
            authors: authors.map(str::to_string),
            ..Default::default()
        },
        None,
        None,
        ext,
        &bookclerk_config::posix_replacement_characters(),
    )
}

/// Build a storage key from optional classic Libation folder/file templates.
#[must_use]
pub fn storage_key(
    ctx: &NamingContext,
    folder_template: Option<&str>,
    file_template: Option<&str>,
    ext: &str,
) -> String {
    storage_key_with_rules(
        ctx,
        folder_template,
        file_template,
        ext,
        &bookclerk_config::posix_replacement_characters(),
    )
}

/// Like [`storage_key`] but applies classic `ReplacementCharacters`.
#[must_use]
pub fn storage_key_with_rules(
    ctx: &NamingContext,
    folder_template: Option<&str>,
    file_template: Option<&str>,
    ext: &str,
    replacement_rules: &[ReplacementRule],
) -> String {
    storage_key_with_contexts(
        ctx,
        ctx,
        folder_template,
        file_template,
        ext,
        replacement_rules,
        PathLimits::default(),
    )
}

/// Build a storage key using separate folder and file naming contexts.
///
/// Used when `SavePodcastsToParentFolder` evaluates the folder template against
/// the podcast parent while the file template still uses the episode.
#[must_use]
pub fn storage_key_with_contexts(
    folder_ctx: &NamingContext,
    file_ctx: &NamingContext,
    folder_template: Option<&str>,
    file_template: Option<&str>,
    ext: &str,
    replacement_rules: &[ReplacementRule],
    path_limits: PathLimits,
) -> String {
    let render = |folder_ctx: &NamingContext, file_ctx: &NamingContext| {
        render_storage_key(
            folder_ctx,
            file_ctx,
            folder_template,
            file_template,
            ext,
            replacement_rules,
        )
    };
    let key = render(folder_ctx, file_ctx);
    let altered = render(&altered_language(folder_ctx), &altered_language(file_ctx));
    let limited = limit_keeping_language(&key, &altered, path_limits, file_ctx);
    if limited != key {
        tracing::debug!(
            original = %key,
            truncated = %limited,
            max_filename_length = path_limits.max_filename_length,
            max_storage_key_bytes = path_limits.max_storage_key_bytes,
            "storage key truncated to filesystem path limits"
        );
    }
    limited
}

/// `ctx` with its language's last character changed
/// ([`altered_code`]): a name rendered from it differs from the real one
/// exactly where the whole language code made it in.
fn altered_language(ctx: &NamingContext) -> NamingContext {
    NamingContext {
        language: ctx.language.as_deref().map(altered_code),
        ..ctx.clone()
    }
}

/// `language` with its last character replaced by another letter (`x`,
/// or `y` for a code ending in `x`). Shortening cuts a name from its end,
/// so a name keeps the whole code exactly when it still differs from the
/// one rendered with this code.
fn altered_code(language: &str) -> String {
    let mut chars: Vec<char> = language.chars().collect();
    match chars.last_mut() {
        Some(last) => {
            *last = if last.eq_ignore_ascii_case(&'x') {
                'y'
            } else {
                'x'
            }
        }
        None => chars.push('x'),
    }
    chars.into_iter().collect()
}

/// The storage key [`storage_key_with_contexts`] renders, before path
/// limits apply.
fn render_storage_key(
    folder_ctx: &NamingContext,
    file_ctx: &NamingContext,
    folder_template: Option<&str>,
    file_template: Option<&str>,
    ext: &str,
    replacement_rules: &[ReplacementRule],
) -> String {
    let folder_book = to_book_context(folder_ctx);
    let folder_chapter = to_chapter_context(folder_ctx);
    let file_book = to_book_context(file_ctx);
    let file_chapter = to_chapter_context(file_ctx);
    let rules = effective_rules(replacement_rules);
    let defaults = profile_defaults();

    let folder_parts = expand_folder_segments(
        folder_template.unwrap_or(defaults.folder.as_str()),
        &folder_book,
        folder_chapter.as_ref(),
        &rules,
    );
    let file = expand_file_segment(
        file_template.unwrap_or(defaults.file.as_str()),
        &file_book,
        file_chapter.as_ref(),
        &rules,
    );
    let file = if file.is_empty() {
        harden_segment(&bookclerk_naming::apply_path_replacements(
            &file_ctx.asin,
            &rules,
        ))
    } else {
        file
    };

    let ext = ext.trim_start_matches('.');
    let mut parts = folder_parts;
    parts.push(format!("{file}.{ext}"));
    parts.join("/")
}

/// Storage key for a split chapter file.
#[must_use]
pub fn chapter_storage_key(
    ctx: &NamingContext,
    folder_template: Option<&str>,
    chapter_file_template: Option<&str>,
    replacement_rules: &[ReplacementRule],
    chapter_number: usize,
    chapter_title: &str,
    ext: &str,
) -> String {
    chapter_storage_key_with_folder(
        ctx,
        ctx,
        folder_template,
        chapter_file_template,
        replacement_rules,
        chapter_number,
        chapter_title,
        ext,
        PathLimits::default(),
    )
}

/// Chapter storage key with a separate folder naming context (podcast parent folder).
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn chapter_storage_key_with_folder(
    folder_ctx: &NamingContext,
    file_ctx: &NamingContext,
    folder_template: Option<&str>,
    chapter_file_template: Option<&str>,
    replacement_rules: &[ReplacementRule],
    chapter_number: usize,
    chapter_title: &str,
    ext: &str,
    path_limits: PathLimits,
) -> String {
    let naming = ChapterNaming {
        folder_ctx,
        file_ctx,
        folder_template,
        chapter_file_template,
        replacement_rules,
        path_limits,
    };
    naming.key(chapter_number, chapter_title, ext, NumberPlace::Template)
}

/// How a split book's chapter files are named: what
/// [`chapter_storage_key_with_folder`] takes for every chapter alike.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChapterNaming<'a> {
    /// The context the folder is named by.
    pub(crate) folder_ctx: &'a NamingContext,
    /// The context the files are named by.
    pub(crate) file_ctx: &'a NamingContext,
    /// The folder template; the default profile's when `None`.
    pub(crate) folder_template: Option<&'a str>,
    /// The chapter file template; the default profile's when `None`.
    pub(crate) chapter_file_template: Option<&'a str>,
    /// What replaces the characters a file name can't hold.
    pub(crate) replacement_rules: &'a [ReplacementRule],
    /// The file name and whole-key limits.
    pub(crate) path_limits: PathLimits,
}

/// Where a chapter's file name says its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumberPlace {
    /// Where the template writes it, or at the end when it is not in the
    /// name ([`keep_chapter_number`]).
    Template,
    /// At the end, whatever the template writes.
    End,
}

impl ChapterNaming<'_> {
    /// The storage keys of a whole split, no two alike.
    ///
    /// Each chapter is named on its own first. Titles that spell out
    /// numbers can still give two chapters one name (one keeps the number
    /// its template wrote, the other gets one at the end); every name of
    /// the split then ends with its chapter's number, which no two share.
    /// Names that differ only in case count as one, as a destination may
    /// not tell them apart.
    ///
    /// # Arguments
    ///
    /// * `chapters` - Each chapter's title and file extension, in order.
    ///
    /// # Returns
    ///
    /// One key per chapter, in the same order.
    pub(crate) fn keys(&self, chapters: &[(&str, &str)]) -> Vec<String> {
        let named = |place: NumberPlace| -> Vec<String> {
            chapters
                .iter()
                .enumerate()
                .map(|(idx, (title, ext))| self.key(idx + 1, title, ext, place))
                .collect()
        };
        let keys = named(NumberPlace::Template);
        let distinct: std::collections::HashSet<String> =
            keys.iter().map(|key| key.to_lowercase()).collect();
        if distinct.len() == keys.len() {
            keys
        } else {
            named(NumberPlace::End)
        }
    }

    /// The storage key of chapter `chapter_number` (from 1), its number
    /// written at `place`.
    fn key(
        &self,
        chapter_number: usize,
        chapter_title: &str,
        ext: &str,
        place: NumberPlace,
    ) -> String {
        let (folder_ctx, file_ctx) = (self.folder_ctx, self.file_ctx);
        let path_limits = self.path_limits;
        let render = |number: usize, folder_ctx: &NamingContext, file_ctx: &NamingContext| {
            render_chapter_key(
                folder_ctx,
                file_ctx,
                self.folder_template,
                self.chapter_file_template,
                self.replacement_rules,
                number,
                chapter_title,
                ext,
            )
        };
        let shorten = |number: usize| {
            let key = render(number, folder_ctx, file_ctx);
            let altered = render(
                number,
                &altered_language(folder_ctx),
                &altered_language(file_ctx),
            );
            let limited = limit_keeping_language(&key, &altered, path_limits, file_ctx);
            (key, limited)
        };
        let (key, limited) = shorten(chapter_number);
        let limited = match place {
            NumberPlace::Template => {
                keep_chapter_number(&key, limited, chapter_number, path_limits, file_ctx, || {
                    shorten(altered_number(chapter_number)).1
                })
            }
            NumberPlace::End => end_with_number(&key, chapter_number, path_limits, file_ctx),
        };
        if limited != key {
            tracing::debug!(
                original = %key,
                truncated = %limited,
                "chapter storage key truncated to filesystem path limits"
            );
        }
        limited
    }
}

/// `number` with its last digit changed: a name rendered with it differs
/// from the real one, after shortening, exactly where the whole number made
/// it in, because shortening cuts from the end.
fn altered_number(number: usize) -> usize {
    if number % 10 == 9 {
        number - 1
    } else {
        number + 1
    }
}

/// `limited`, chapter `number`'s key within limits, still telling its
/// chapter apart from the copy's others.
///
/// A chapter template may leave the number out, or write it after a long
/// title, where shortening cuts it and every chapter gets one key. When the number is
/// not in the name (the key shortened for another number is the same), the file
/// name ends with ` - <number>`, before the ` (<language>)` of a copy
/// written once per language, and only what comes before is shortened.
///
/// # Arguments
///
/// * `key` - The key as rendered, before limits.
/// * `limited` - `key` within `limits`.
/// * `number` - The chapter's number, from 1.
/// * `limits` - The file name and whole-key limits.
/// * `ctx` - The file's naming context, for its language.
/// * `other` - The shortened key of a chapter whose number differs in its
///   last digit ([`altered_number`]).
///
/// # Returns
///
/// The key to store the chapter at.
fn keep_chapter_number(
    key: &str,
    limited: String,
    number: usize,
    limits: PathLimits,
    ctx: &NamingContext,
    other: impl FnOnce() -> String,
) -> String {
    let language = language_suffix(ctx);
    // A file system destination cuts longer names than its own limit, so
    // the number must survive that too.
    let stored = |key: &str| within_filesystem_component(key, &language);
    let kept = stored(&limited);
    if kept != stored(&other()) {
        return limited;
    }
    end_with_number(key, number, limits, ctx)
}

/// `key`, a chapter's key before limits, shortened to `limits` with
/// ` - <number>` at the end of its file name, before the ` (<language>)` of a
/// copy written once per language.
fn end_with_number(key: &str, number: usize, limits: PathLimits, ctx: &NamingContext) -> String {
    let language = language_suffix(ctx);
    let keep = format!(" - {number}{language}");
    let numbered = with_file_stem(key, |stem| {
        format!("{}{keep}", stem.strip_suffix(&language).unwrap_or(stem))
    });
    within_filesystem_component(
        &enforce_storage_key_limits_keeping(&numbered, limits, &keep),
        &keep,
    )
}

/// The chapter key [`chapter_storage_key_with_folder`] renders, before
/// path limits apply.
#[allow(clippy::too_many_arguments)]
fn render_chapter_key(
    folder_ctx: &NamingContext,
    file_ctx: &NamingContext,
    folder_template: Option<&str>,
    chapter_file_template: Option<&str>,
    replacement_rules: &[ReplacementRule],
    chapter_number: usize,
    chapter_title: &str,
    ext: &str,
) -> String {
    let mut ch_ctx = file_ctx.clone();
    ch_ctx.chapter_number = Some(chapter_number as u32);
    ch_ctx.chapter_title = Some(chapter_title.to_string());

    let folder_book = to_book_context(folder_ctx);
    let file_book = to_book_context(&ch_ctx);
    let chapter = to_chapter_context(&ch_ctx);
    let rules = effective_rules(replacement_rules);
    let defaults = profile_defaults();

    let folder_parts = expand_folder_segments(
        folder_template.unwrap_or(defaults.folder.as_str()),
        &folder_book,
        chapter.as_ref(),
        &rules,
    );
    let file = expand_file_segment(
        chapter_file_template.unwrap_or(defaults.chapter_file.as_str()),
        &file_book,
        chapter.as_ref(),
        &rules,
    );

    let ext = ext.trim_start_matches('.');
    if folder_parts.is_empty() {
        format!("{file}.{ext}")
    } else {
        format!("{}/{file}.{ext}", folder_parts.join("/"))
    }
}

/// The ` (<language>)` suffix a copy written once per language ends its file
/// names with, kept whole when a long name is shortened so the languages'
/// files stay apart; empty for a copy in no one language.
fn language_suffix(ctx: &NamingContext) -> String {
    ctx.language
        .as_deref()
        .map(|language| format!(" ({language})"))
        .unwrap_or_default()
}

/// `key` within `limits`, still naming the copy's language when it has
/// one ([`NamingContext::language`]), so two languages' files never share
/// a key. `altered` is the same name rendered with the code's last
/// character changed ([`altered_code`]): where the two still differ after
/// shortening, at the code as written
/// ([`names_language_where_they_differ`]), the whole code is in the name (a file name ending with
/// ` (<language>)` keeps it whole). Where they don't (a `<language>` tag
/// inside a condition that rendered empty, or a code cut by shortening),
/// the file name gains ` (<language>)` at its end. With no room even for
/// that, the file is named by its language alone.
fn limit_keeping_language(
    key: &str,
    altered: &str,
    limits: PathLimits,
    ctx: &NamingContext,
) -> String {
    let suffix = language_suffix(ctx);
    let Some(language) = ctx.language.as_deref().filter(|_| !suffix.is_empty()) else {
        return enforce_storage_key_limits_keeping(key, limits, &suffix);
    };
    let altered_suffix = format!(" ({})", altered_code(language));
    let limit = |key: &str, keep: &str| {
        within_filesystem_component(&enforce_storage_key_limits_keeping(key, limits, keep), keep)
    };
    let distinct = |key: &str, altered: &str| {
        let limited = limit(key, &suffix);
        let other = limit(altered, &altered_suffix);
        names_language_where_they_differ(&limited, &other, language).then_some(limited)
    };
    if let Some(limited) = distinct(key, altered) {
        return limited;
    }
    let suffixed = with_file_stem(key, |stem| format!("{stem}{suffix}"));
    // Only the added suffix tells the two apart now.
    let altered = with_file_stem(key, |stem| format!("{stem}{altered_suffix}"));
    if let Some(limited) = distinct(&suffixed, &altered) {
        return limited;
    }
    // Too little room for ` (<language>)`: the language alone is the name.
    let bare = with_file_stem(key, |_| language.to_owned());
    limit(&bare, language)
}

/// `key` with its folder and file names cut, where needed, to the
/// [`bookclerk_storage::key_syntax::MAX_FILESYSTEM_COMPONENT`] bytes a
/// filesystem destination later cuts every name to (keeping only the
/// extension), here keeping `keep` on the file name instead, so a
/// language's suffix survives a limit of `0` or above that size. A
/// language that only a cut folder name carried is then lost here, where
/// [`limit_keeping_language`] sees it and gives the file name its suffix.
fn within_filesystem_component(key: &str, keep: &str) -> String {
    let file = key.rsplit('/').next().unwrap_or(key);
    let most = bookclerk_storage::key_syntax::MAX_FILESYSTEM_COMPONENT;
    if key.split('/').all(|segment| segment.len() <= most) {
        return key.to_owned();
    }
    let ext = file.rsplit_once('.').map_or(0, |(_, ext)| ext.len() + 1);
    let cap = PathLimits {
        max_filename_length: most.saturating_sub(ext),
        max_storage_key_bytes: 0,
        measure: bookclerk_config::PathLengthMeasure::Utf8Bytes,
    };
    enforce_storage_key_limits_keeping(key, cap, keep)
}

/// True when `key` and `altered` (the same name rendered with the code's
/// last character changed) first differ inside an occurrence of
/// `language` itself (any case) in `key`: the name carries the code as
/// written. A replacement rule may rewrite the code's letters (`en` and
/// `es` both read `ez`), so names that differ only because the altered
/// code rendered differently prove nothing.
fn names_language_where_they_differ(key: &str, altered: &str, language: &str) -> bool {
    let Some(at) = key
        .bytes()
        .zip(altered.bytes())
        .position(|(a, b)| a != b)
        .or_else(|| (key.len() != altered.len()).then(|| key.len().min(altered.len())))
    else {
        return false;
    };
    let (key, language) = (key.as_bytes(), language.as_bytes());
    if language.is_empty() {
        return false;
    }
    (at.saturating_sub(language.len() - 1)..=at).any(|start| {
        key.get(start..start + language.len())
            .is_some_and(|window| window.eq_ignore_ascii_case(language))
    })
}

/// `key` with its file name's stem (the part before the last `.`)
/// replaced by `stem` applied to it; the folders and extension stay.
fn with_file_stem(key: &str, stem: impl FnOnce(&str) -> String) -> String {
    let (folder, file) = match key.rsplit_once('/') {
        Some((folder, file)) => (Some(folder), file),
        None => (None, key),
    };
    let named = match file.rsplit_once('.') {
        Some((old, ext)) => format!("{}.{ext}", stem(old)),
        None => stem(file),
    };
    match folder {
        Some(folder) => format!("{folder}/{named}"),
        None => named,
    }
}

/// Expand a folder template into hardened, non-empty path segments.
fn expand_folder_segments(
    template: &str,
    book: &BookContext,
    chapter: Option<&ChapterContext>,
    rules: &[ReplacementRule],
) -> Vec<String> {
    bookclerk_naming::expand_folder(template, book, chapter, rules)
        .unwrap_or_default()
        .into_iter()
        .map(|s| harden_segment(&s))
        .filter(|s| !s.is_empty())
        .collect()
}

/// Expand a file template into a single hardened filename component.
fn expand_file_segment(
    template: &str,
    book: &BookContext,
    chapter: Option<&ChapterContext>,
    rules: &[ReplacementRule],
) -> String {
    harden_segment(
        &bookclerk_naming::expand_filename(template, book, chapter, rules).unwrap_or_default(),
    )
}

/// Replace the audio file extension on a storage key (e.g. `.m4b` → `.mp3`).
#[must_use]
pub fn swap_audio_extension(key: &str, new_ext: &str) -> String {
    let ext = new_ext.trim_start_matches('.');
    key.rsplit_once('.')
        .map(|(stem, _)| format!("{stem}.{ext}"))
        .unwrap_or_else(|| format!("{key}.{ext}"))
}

/// Replace the audio file extension on a storage key with a sidecar suffix.
#[must_use]
pub fn sidecar_key(audio_storage_key: &str, suffix: &str) -> String {
    let base = audio_storage_key
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(audio_storage_key);
    format!("{base}.{suffix}")
}

/// Basename of the acquired audio file (for `.cue` `FILE` lines).
#[must_use]
pub fn audio_basename(storage_key: &str) -> String {
    storage_key
        .rsplit('/')
        .next()
        .unwrap_or(storage_key)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_key_replaces_audio_extension() {
        assert_eq!(
            sidecar_key("Author/Title/B00X.m4b", "pdf"),
            "Author/Title/B00X.pdf"
        );
    }

    #[test]
    fn builds_safe_key() {
        // With no rules, only harden_segment runs — `/` in authors would inject
        // segments, so acquire always passes resolved rules. Explicit Windows
        // map matches classic sanitization. Default Audiobookshelf profile uses
        // first author + title short in the folder and Title [ASIN] as the file.
        let key = storage_key_with_rules(
            &NamingContext {
                asin: "B00X".into(),
                title: "Hello: World".into(),
                authors: Some("A/B".into()),
                ..Default::default()
            },
            None,
            None,
            "m4b",
            &bookclerk_config::windows_replacement_characters(),
        );
        assert_eq!(key, "A_B/Hello/Hello_ World [B00X].m4b");
    }

    #[test]
    fn posix_keeps_colon() {
        let key = storage_key_with_rules(
            &NamingContext {
                asin: "B00X".into(),
                title: "Hello: World".into(),
                authors: Some("Jane Doe".into()),
                ..Default::default()
            },
            None,
            None,
            "m4b",
            &bookclerk_config::posix_replacement_characters(),
        );
        assert_eq!(key, "Jane Doe/Hello/Hello: World [B00X].m4b");
    }

    #[test]
    fn audiobookshelf_profile_names_series_and_sequence() {
        let ctx = NamingContext {
            asin: "B00EXAMPLE1".into(),
            title: "Wizards First Rule: A Novel".into(),
            authors: Some("Terry Goodkind, Extra Author".into()),
            narrators: Some("Sam Tsoutsouvas".into()),
            series: Some("Sword of Truth".into()),
            series_index: Some("1".into()),
            year_published: Some(1994),
            ..Default::default()
        };
        let templates = resolve_templates(NamingProfile::Audiobookshelf, None, None, None);
        let key = storage_key(&ctx, Some(&templates.folder), Some(&templates.file), "m4b");
        assert_eq!(
            key,
            "Terry Goodkind/Sword of Truth/1 - Wizards First Rule/Wizards First Rule: A Novel [B00EXAMPLE1].m4b"
        );
    }

    #[test]
    fn audiobookshelf_file_joins_subtitle() {
        let ctx = NamingContext {
            asin: "B00X".into(),
            title: "Main".into(),
            subtitle: Some("Sub".into()),
            authors: Some("Jane Doe".into()),
            ..Default::default()
        };
        let templates = resolve_templates(NamingProfile::Audiobookshelf, None, None, None);
        let key = storage_key(&ctx, Some(&templates.folder), Some(&templates.file), "m4b");
        assert_eq!(key, "Jane Doe/Main/Main: Sub [B00X].m4b");
    }

    #[test]
    fn audiobookshelf_profile_skips_missing_optional_fields() {
        let ctx = NamingContext {
            asin: "B00X".into(),
            title: "Standalone".into(),
            authors: Some("Jane Doe".into()),
            ..Default::default()
        };
        let templates = resolve_templates(NamingProfile::Audiobookshelf, None, None, None);
        let key = storage_key(&ctx, Some(&templates.folder), Some(&templates.file), "m4b");
        assert_eq!(key, "Jane Doe/Standalone/Standalone [B00X].m4b");
    }

    #[test]
    fn classic_profile_matches_bookclerk_desktop_defaults() {
        let ctx = NamingContext {
            asin: "B00X".into(),
            title: "Hello: World".into(),
            authors: Some("Jane Doe".into()),
            ..Default::default()
        };
        let templates = resolve_templates(NamingProfile::Classic, None, None, None);
        let key = storage_key(&ctx, Some(&templates.folder), Some(&templates.file), "m4b");
        assert_eq!(key, "Hello [B00X] [B00X]/Hello: World [B00X].m4b");
    }

    #[test]
    fn classic_templates() {
        let ctx = NamingContext {
            asin: "B00EXAMPLE1".into(),
            title: "Cool Book".into(),
            authors: Some("Jane Doe, John Smith".into()),
            narrators: Some("Reader".into()),
            series: Some("Cool Series".into()),
            series_index: Some("2".into()),
            account_id: None,
            ..Default::default()
        };
        let key = storage_key(
            &ctx,
            Some("<author>/<title>"),
            Some("<title> [<asin>]"),
            "m4b",
        );
        assert_eq!(
            key,
            "Jane Doe, John Smith/Cool Book/Cool Book [B00EXAMPLE1].m4b"
        );
    }

    #[test]
    fn conditional_series_tag() {
        // Legacy `<if series>…<end if>` syntax routed through the naming engine.
        let ctx = NamingContext {
            series: Some("S".into()),
            title: "T".into(),
            asin: "B00X".into(),
            ..Default::default()
        };
        let key = storage_key(
            &ctx,
            Some("folder"),
            Some("<if series>[<series>] <end if><title>"),
            "m4b",
        );
        assert_eq!(key, "folder/[S] T.m4b");
    }

    #[test]
    fn chapter_key_uses_engine() {
        let ctx = NamingContext {
            asin: "B00X".into(),
            title: "Book".into(),
            authors: Some("Jane Doe".into()),
            ..Default::default()
        };
        let key = chapter_storage_key(
            &ctx,
            Some("<author>/<title>"),
            Some("<ch# 0> - <chapter title>"),
            &[],
            3,
            "Intro",
            "m4b",
        );
        assert_eq!(key, "Jane Doe/Book/3 - Intro.m4b");
    }

    #[test]
    fn truncates_oversized_segments() {
        let long_title = format!("{}: Extra", "A".repeat(300));
        let key = storage_key_with_rules(
            &NamingContext {
                asin: "B00X".into(),
                title: long_title,
                authors: Some("Jane Doe".into()),
                ..Default::default()
            },
            None,
            None,
            "m4b",
            &bookclerk_config::posix_replacement_characters(),
        );
        for part in key.split('/') {
            assert!(
                part.len() <= 255,
                "segment exceeds 255 bytes: {} ({})",
                part.len(),
                part
            );
        }
        assert!(key.contains("[B00X]"));
        assert!(key.ends_with(".m4b"));
    }

    #[test]
    fn a_shortened_name_keeps_its_language() {
        let file_template = format!("{} (<language>)", profile_defaults().file);
        let keys: Vec<String> = ["en", "es"]
            .iter()
            .map(|language| {
                let ctx = NamingContext {
                    asin: "B00X".into(),
                    title: "A".repeat(300),
                    authors: Some("Jane Doe".into()),
                    language: Some((*language).to_owned()),
                    ..Default::default()
                };
                let key = storage_key_with_rules(
                    &ctx,
                    None,
                    Some(&file_template),
                    "mp3",
                    &bookclerk_config::posix_replacement_characters(),
                );
                let file = key.rsplit('/').next().unwrap_or_default();
                assert!(file.len() <= 255, "{file}");
                assert!(file.ends_with(&format!(" ({language}).mp3")), "{file}");
                let mut chapter_ctx = ctx.clone();
                chapter_ctx.title = "B".repeat(300);
                let chapter = chapter_storage_key_with_folder(
                    &chapter_ctx,
                    &chapter_ctx,
                    None,
                    Some("<title> - <ch#> (<language>)"),
                    &[],
                    1,
                    "Intro",
                    "mp3",
                    PathLimits::default(),
                );
                assert!(
                    chapter.ends_with(&format!(" ({language}).mp3")),
                    "{chapter}"
                );
                key
            })
            .collect();
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn shortened_chapter_names_keep_their_numbers() {
        let names = |template: &str, language: Option<&str>, max_filename_length: usize| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "A".repeat(300),
                language: language.map(str::to_owned),
                ..Default::default()
            };
            [1, 2, 9, 10, 11, 12, 100]
                .map(|number| {
                    let key = chapter_storage_key_with_folder(
                        &ctx,
                        &ctx,
                        Some("d"),
                        Some(template),
                        &[],
                        number,
                        "Intro",
                        "m4b",
                        PathLimits {
                            max_filename_length,
                            ..PathLimits::default()
                        },
                    );
                    key.strip_prefix("d/").unwrap().to_owned()
                })
                .to_vec()
        };
        for template in ["<title> - <ch#>", "<title>", "<title> - <ch#> - <ch title>"] {
            for language in [None, Some("en")] {
                for limit in [64, 255, 0] {
                    let names = names(template, language, limit);
                    let most = if limit == 0 { 255 } else { limit };
                    let distinct: std::collections::HashSet<_> = names.iter().collect();
                    assert_eq!(distinct.len(), names.len(), "{names:?}");
                    assert!(names.iter().all(|name| name.len() <= most), "{names:?}");
                    let end = language.map_or(String::new(), |code| format!(" ({code})"));
                    assert!(names[5].ends_with(&format!(" - 12{end}.m4b")), "{names:?}");
                }
            }
        }
        // A short name with no number in its template gets one too.
        let ctx = NamingContext {
            title: "Dune".into(),
            ..Default::default()
        };
        assert_eq!(
            chapter_storage_key_with_folder(
                &ctx,
                &ctx,
                Some("d"),
                Some("<title>"),
                &[],
                3,
                "Intro",
                "m4b",
                PathLimits::default(),
            ),
            "d/Dune - 3.m4b"
        );
        // A number shortening never reaches stays where the template put it.
        assert_eq!(
            names("<ch#> - <title>", None, 64)[1],
            format!("2 - {}.m4b", "A".repeat(56))
        );
        // Two languages' chapters stay apart as well.
        assert_ne!(
            names("<title> - <ch#>", Some("en"), 64),
            names("<title> - <ch#>", Some("es"), 64)
        );
    }

    /// Chapter 1's number is cut and goes at the end, where chapter 2's
    /// title and kept number spell the same name: the split numbers every
    /// name at the end instead.
    #[test]
    fn titles_that_spell_out_numbers_never_share_a_chapter_name() {
        let ctx = NamingContext {
            title: "B - 1".into(),
            ..Default::default()
        };
        let long = "\u{e9}".repeat(24);
        let first = format!("{long} - 2 - B{}", "Z".repeat(100));
        let naming = ChapterNaming {
            folder_ctx: &ctx,
            file_ctx: &ctx,
            folder_template: Some("d"),
            chapter_file_template: Some("<ch title> - <ch#> - <title>"),
            replacement_rules: &[],
            path_limits: PathLimits {
                max_filename_length: 64,
                ..PathLimits::default()
            },
        };
        let alone =
            |number: usize, title: &str| naming.key(number, title, "m4b", NumberPlace::Template);
        assert_eq!(alone(1, &first), alone(2, &long), "the names collide");
        let keys = naming.keys(&[(&first, "m4b"), (&long, "m4b")]);
        assert!(keys[0].ends_with(" - 1.m4b"), "{keys:?}");
        assert!(keys[1].ends_with(" - 2.m4b"), "{keys:?}");
        assert!(keys.iter().all(|key| key.len() <= 66), "{keys:?}");
        // A split whose names differ keeps the template's.
        let keys = naming.keys(&[("One", "m4b"), ("Two", "m4b")]);
        assert_eq!(keys, ["d/One - 1 - B - 1.m4b", "d/Two - 2 - B - 1.m4b"]);
    }

    #[test]
    fn a_language_mid_name_survives_shortening() {
        let keys: Vec<String> = ["en", "es"]
            .iter()
            .map(|language| {
                let ctx = NamingContext {
                    asin: "B00X".into(),
                    title: "A".repeat(300),
                    language: Some((*language).to_owned()),
                    ..Default::default()
                };
                let key = storage_key_with_rules(
                    &ctx,
                    Some("d"),
                    Some("<title> (<language>) extra"),
                    "mp3",
                    &[],
                );
                let file = key.rsplit('/').next().unwrap_or_default();
                assert!(file.len() <= 255, "{file}");
                assert!(file.ends_with(&format!(" ({language}).mp3")), "{file}");
                key
            })
            .collect();
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn a_language_that_renders_empty_or_has_no_room_still_names_the_file() {
        let key = |language: &str, file_template: &str, max_filename_length| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "A".repeat(40),
                language: Some(language.to_owned()),
                ..Default::default()
            };
            storage_key_with_contexts(
                &ctx,
                &ctx,
                Some("d"),
                Some(file_template),
                "mp3",
                &[],
                PathLimits {
                    max_filename_length,
                    ..PathLimits::default()
                },
            )
        };
        // A `<language>` tag inside a condition that is false for this
        // book (no series) renders nothing: the name gains the language.
        let conditional = "<title><has series-> (<language>)<-has>";
        assert_eq!(
            key("en", conditional, 255),
            format!("d/{} (en).mp3", "A".repeat(40))
        );
        assert_eq!(
            key("es", conditional, 255),
            format!("d/{} (es).mp3", "A".repeat(40))
        );
        // Eight bytes leave no room for ` (en)`: the language is the name.
        assert_eq!(key("en", "<title> (<language>)", 8), "d/en.mp3");
        assert_eq!(key("es", "<title> (<language>)", 8), "d/es.mp3");
        // Title words that spell both codes do not stand in for a language
        // the template left out.
        let titled = |language: &str| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "It Is What It Is".into(),
                language: Some(language.to_owned()),
                ..Default::default()
            };
            storage_key_with_contexts(
                &ctx,
                &ctx,
                Some("<title><has series-> (<language>)<-has>"),
                Some("<title>"),
                "mp3",
                &[],
                PathLimits::default(),
            )
        };
        // A code that shortening would cut moves whole to the end.
        let cut = |language: &str| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "A".repeat(249),
                language: Some(language.to_owned()),
                ..Default::default()
            };
            storage_key_with_contexts(
                &ctx,
                &ctx,
                Some("Books"),
                Some("<title>-<language>-audio"),
                "mp3",
                &[],
                PathLimits::default(),
            )
        };
        let (en, es) = (cut("en"), cut("es"));
        assert_ne!(en, es);
        assert!(
            en.ends_with(" (en).mp3") && es.ends_with(" (es).mp3"),
            "{en} {es}"
        );
        assert_eq!(titled("it"), "It Is What It Is/It Is What It Is (it).mp3");
        assert_eq!(titled("is"), "It Is What It Is/It Is What It Is (is).mp3");
        // Replacement rules that rewrite the code's letters (`en` and `es`
        // both read `ez`) leave the name to gain the code as written.
        let replaced = |language: &str| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "Book".into(),
                language: Some(language.to_owned()),
                ..Default::default()
            };
            let rule = |find: &str| ReplacementRule {
                find: find.into(),
                replace: "z".into(),
            };
            storage_key_with_contexts(
                &ctx,
                &ctx,
                Some("Books"),
                Some("<title> (<language>)"),
                "mp3",
                &[rule("n"), rule("s")],
                PathLimits::default(),
            )
        };
        // No limit set, a filesystem still cuts each name to 255 bytes:
        // the language survives that cut too.
        let unlimited = |language: &str| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "A".repeat(300),
                language: Some(language.to_owned()),
                ..Default::default()
            };
            storage_key_with_contexts(
                &ctx,
                &ctx,
                Some("Books"),
                Some("<title>"),
                "mp3",
                &[],
                PathLimits {
                    max_filename_length: 0,
                    ..PathLimits::default()
                },
            )
        };
        let (en, es) = (unlimited("en"), unlimited("es"));
        assert!(
            en.ends_with(" (en).mp3") && es.ends_with(" (es).mp3"),
            "{en} {es}"
        );
        assert!(en.rsplit('/').next().unwrap().len() <= 255, "{en}");
        // A language that only an oversized folder name carries would be
        // cut off there: the file name carries it as well.
        let in_folder = |language: &str| {
            let ctx = NamingContext {
                asin: "B00X".into(),
                title: "A".repeat(300),
                language: Some(language.to_owned()),
                ..Default::default()
            };
            storage_key_with_contexts(
                &ctx,
                &ctx,
                Some("<title> (<language>)"),
                Some("Book"),
                "mp3",
                &[],
                PathLimits {
                    max_filename_length: 0,
                    ..PathLimits::default()
                },
            )
        };
        let (en, es) = (in_folder("en"), in_folder("es"));
        assert!(
            en.ends_with("/Book (en).mp3") && es.ends_with("/Book (es).mp3"),
            "{en} {es}"
        );
        assert!(en.split('/').all(|segment| segment.len() <= 255), "{en}");
        let (en, es) = (replaced("en"), replaced("es"));
        assert_ne!(en, es);
        assert!(
            en.ends_with(" (en).mp3") && es.ends_with(" (es).mp3"),
            "{en} {es}"
        );
    }

    #[test]
    fn new_conditional_syntax() {
        let ctx = NamingContext {
            asin: "B00X".into(),
            title: "T".into(),
            is_abridged: true,
            ..Default::default()
        };
        let key = storage_key(
            &ctx,
            Some("d"),
            Some("<if abridged->[abr] <-if abridged><title>"),
            "m4b",
        );
        assert_eq!(key, "d/[abr] T.m4b");
    }
}
