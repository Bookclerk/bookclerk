//! Keeps what other packages take from this crate current, and runs the
//! cases the TypeScript and Python checks share.
// Test code: a failed assertion or a missing file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;

use base64::Engine as _;
use bookclerk_theme::{
    classic_web_css, json_schema, ColorRole, Corners, EmailRole, PackagedTheme, Spacing, Theme,
    ThemeSource,
};

/// The repository's root.
fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `classic.json`, as the SDKs carry it.
const CLASSIC: &str = include_str!("../src/classic.json");

/// The email library's classic theme as a TypeScript module.
fn email_module() -> String {
    let classic = Theme::classic();
    let email = classic.email();
    let mut out = String::from(
        "/**\n * The classic theme's email values.\n *\n * Generated from crates/bookclerk-theme/src/classic.json. Do not edit; run\n * `UPDATE_THEME=1 cargo test -p bookclerk-theme`.\n *\n * @module\n */\n\n/** Classic email colours, fonts and corner radius. */\nexport const CLASSIC = {\n",
    );
    for role in EmailRole::ALL {
        out.push_str(&format!(
            "  {}: \"{}\",\n",
            role.key(),
            email.palette.get(role)
        ));
    }
    out.push_str(&format!(
        "  headingFont: \"{}\",\n",
        email.heading_font.css()
    ));
    out.push_str(&format!(
        "  bodyFont:\n    \"{}\",\n",
        email.body_font.css()
    ));
    out.push_str(&format!(
        "  cornerRadiusPx: {},\n}} as const;\n",
        classic.corners().email_px()
    ));
    out
}

/// The classic look and the example themes, as the web app's page
/// screenshots serve them.
fn sample_themes() -> String {
    let mut themes = serde_json::Map::new();
    let describe = |theme: &Theme, css: String| {
        let document: serde_json::Value = serde_json::from_str(&theme.to_json()).unwrap();
        serde_json::json!({
            "revision": theme.revision().as_str(),
            "document": document,
            "css": css,
        })
    };
    themes.insert(
        "classic".into(),
        describe(&Theme::classic(), "/* The classic look. */\n".into()),
    );
    for (key, folder, name) in [
        ("harbor", "plugins-theme-harbor", "Harbor"),
        ("readingRoom", "plugins-theme-reading-room", "Reading Room"),
    ] {
        let package = repository().join("examples").join(folder);
        let theme = PackagedTheme::read(&package, "theme.json", name)
            .unwrap()
            .theme;
        themes.insert(key.into(), describe(&theme, theme.web_css()));
    }
    let mut themes = serde_json::Value::Object(themes);
    themes.sort_all_objects();
    serde_json::to_string_pretty(&themes).unwrap() + "\n"
}

#[test]
fn files_made_from_the_classic_theme_are_current() {
    let schema = serde_json::to_string_pretty(&json_schema()).unwrap() + "\n";
    let typescript = format!(
        "/**\n * The classic theme, which fills what a theme leaves out.\n *\n * Generated from crates/bookclerk-theme/src/classic.json. Do not edit; run\n * `UPDATE_THEME=1 cargo test -p bookclerk-theme`.\n */\n\n/** The classic theme's colors by section and role; other keys are not listed. */\nexport const CLASSIC_THEME = JSON.parse(`{CLASSIC}`) as Record<\n  \"light\" | \"dark\" | \"player\" | \"email\",\n  Readonly<Record<string, string>>\n>;\n"
    );
    let python = format!(
        "\"\"\"The classic theme, which fills what a theme leaves out.\n\nGenerated from crates/bookclerk-theme/src/classic.json. Do not edit; run\n``UPDATE_THEME=1 cargo test -p bookclerk-theme``.\n\"\"\"\n\nCLASSIC_THEME_JSON = \"\"\"\\\n{CLASSIC}\"\"\"\n"
    );
    let files = [
        ("ui/visual/app/themes.generated.json", sample_themes()),
        ("ui/src/theme.generated.css", classic_web_css()),
        ("packages/email/src/classic.generated.ts", email_module()),
        ("packages/plugin-sdk/src/tools/theme-classic.ts", typescript),
        (
            "packages/plugin-sdk-python/src/bookclerk_plugin_sdk/_theme_classic.py",
            python,
        ),
        ("crates/bookclerk-theme/schema/theme.json", schema),
    ];
    let update = std::env::var_os("UPDATE_THEME").is_some();
    for (path, expected) in files {
        let file = repository().join(path);
        if update {
            std::fs::write(&file, expected).unwrap();
        } else {
            let found = std::fs::read_to_string(&file).unwrap_or_default();
            assert_eq!(
                found.replace("\r\n", "\n"),
                expected,
                "{path} is stale: run `UPDATE_THEME=1 cargo test -p bookclerk-theme`"
            );
        }
    }
}

#[test]
fn shared_cases_get_the_message_they_name() {
    let path = repository().join("crates/bookclerk-plugin-abi/fixtures/tools/theme-cases.json");
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut wrong = Vec::new();
    for case in doc["cases"].as_array().unwrap() {
        let document = case["document"].as_str().unwrap();
        let name = case["plugin_name"].as_str().unwrap_or("Test");
        let got = ThemeSource::parse(document.as_bytes())
            .and_then(|source| {
                source.freeze(name, |path| {
                    let file = case["files"].get(path)?.as_str().unwrap();
                    let engine = base64::engine::general_purpose::STANDARD;
                    Some(engine.decode(file).unwrap())
                })
            })
            .err()
            .map(|error| error.to_string());
        if got.as_deref() != case["error"].as_str() {
            wrong.push(format!("{}: got {got:?}", case["name"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_style_sheet_holds_only_known_variables() {
    let source = r##"{"schemaVersion":1,"corners":"square","spacing":"compact",
        "light":{"accent":"#256b3f"},"typography":{"heading":["Georgia","serif"]}}"##;
    let theme = ThemeSource::parse(source.as_bytes())
        .unwrap()
        .freeze("Forest", |_| None)
        .unwrap();
    let css = theme.web_css();
    assert_eq!(theme.light().get(ColorRole::Accent).to_string(), "#256b3f");
    assert_eq!(
        (theme.corners(), theme.spacing()),
        (Corners::Square, Spacing::Compact)
    );
    for line in [
        "  --color-teal: #256b3f;",
        "  --radius-xl: 0;",
        "  --spacing: 0.235rem;",
        "  --font-display: Georgia, serif;",
        "  --color-scrim: color-mix(in srgb, #0b3553 40%, transparent);",
        "  --color-teal: #5aa8a2;",
    ] {
        assert!(css.lines().any(|l| l == line), "{line}\n{css}");
    }
    assert!(css.starts_with(":root:root {\n"));
    assert_eq!(css.matches('{').count(), 2);
    assert!(!css.contains("url("));
}
