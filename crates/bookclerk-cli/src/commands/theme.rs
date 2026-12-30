//! `bookclerk theme`: the look of the library's web app and email.
//!
//! Reads and writes the library database directly, like `nodes`. Open pages
//! pick the change up from the database within a few seconds.

use bookclerk_config::Config;
use bookclerk_control_plane::{reset_theme, selected_theme, ConfigActor, ThemeSelection};
use bookclerk_plugin_host::{available_themes, use_theme, AvailableTheme};
use clap::Subcommand;
use serde_json::json;

use crate::format_out::{emit, line, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk theme` verbs.
pub enum ThemeCommand {
    /// The installed themes, and which one the library uses.
    List,
    /// Use an installed theme for the web app and email. Run it again after
    /// updating the package to apply its new version.
    Use {
        /// The theme's id, as `theme list` shows it, or its plugin key.
        theme: String,
    },
    /// Go back to the classic look.
    Reset,
}

/// Dispatches a theme verb.
///
/// # Errors
///
/// Returns an error when the library cannot be opened, or the theme is not
/// installed or breaks a rule of the format.
pub async fn run(
    command: ThemeCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let plane = crate::registry::open_host(config).await?;
    let store = &plane.store;
    let actor = ConfigActor::Operator {
        id: "operator".into(),
    };
    match command {
        ThemeCommand::List => {
            let themes = available_themes(store, config).await?;
            let chosen = selected_theme(store).await?;
            let rows: Vec<_> = themes
                .iter()
                .map(|theme| {
                    json!({
                        "plugin_key": theme.plugin_key,
                        "id": theme.id,
                        "name": theme.name,
                        "version": theme.version,
                        "state": state(theme, chosen.as_ref()).as_str(),
                        "problem": theme.theme.as_ref().err(),
                    })
                })
                .collect();
            let body = json!({ "selected": chosen, "themes": rows });
            emit(format, &body, || {
                let used = if chosen.is_none() { " (in use)" } else { "" };
                line(format!("classic{used} Bookclerk's own look"));
                for theme in &themes {
                    let used = match state(theme, chosen.as_ref()) {
                        State::InUse => " (in use)",
                        State::Changed => " (in use, a new version is ready to apply)",
                        State::Ready | State::Broken => "",
                    };
                    line(format!(
                        "{}{used} {} {}",
                        theme.id, theme.name, theme.version
                    ));
                    if let Err(problem) = &theme.theme {
                        line(format!("  can't be used: {problem}"));
                    }
                }
                let gone = chosen.as_ref().filter(|chosen| {
                    !themes
                        .iter()
                        .any(|theme| theme.plugin_key == chosen.plugin_key)
                });
                if let Some(chosen) = gone {
                    line(format!(
                        "in use from a package that is no longer here: {} {}",
                        chosen.plugin_key, chosen.version
                    ));
                }
            })
        }
        ThemeCommand::Use { theme } => {
            let themes = available_themes(store, config).await?;
            let mut matching = themes
                .iter()
                .filter(|found| found.plugin_key == theme || found.id == theme);
            let found = matching
                .next()
                .ok_or_else(|| anyhow::anyhow!("no theme `{theme}` is installed"))?;
            anyhow::ensure!(
                matching.next().is_none(),
                "more than one theme is called `{theme}`; use its plugin key from `theme list --format json`"
            );
            let changed = use_theme(store, &actor, found).await?;
            record(store, changed, Some(found)).await;
            let body = json!({ "changed": changed, "selected": selected_theme(store).await? });
            emit(format, &body, || {
                line(if changed {
                    format!("the library now uses {} {}", found.name, found.version)
                } else {
                    format!("the library already uses {} {}", found.name, found.version)
                });
            })
        }
        ThemeCommand::Reset => {
            let changed = reset_theme(store, &actor).await?;
            record(store, changed, None).await;
            emit(format, &json!({ "changed": changed }), || {
                line(if changed {
                    "the library now uses the classic look"
                } else {
                    "the library already uses the classic look"
                });
            })
        }
    }
}

/// How a listed theme stands to the library's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The library uses exactly this theme.
    InUse,
    /// The library uses this package as it was before it changed.
    Changed,
    /// It can be chosen.
    Ready,
    /// It can't be used.
    Broken,
}

impl State {
    /// Its name in JSON output.
    fn as_str(self) -> &'static str {
        match self {
            Self::InUse => "in_use",
            Self::Changed => "changed",
            Self::Ready => "ready",
            Self::Broken => "broken",
        }
    }
}

/// How `theme` stands to the library's choice.
fn state(theme: &AvailableTheme, chosen: Option<&ThemeSelection>) -> State {
    let Ok(checked) = &theme.theme else {
        return State::Broken;
    };
    match chosen.filter(|chosen| chosen.plugin_key == theme.plugin_key) {
        None => State::Ready,
        Some(chosen) if chosen.revision == checked.revision().as_str() => State::InUse,
        Some(_) => State::Changed,
    }
}

/// Notes a change in the security log, as the web app does.
async fn record(
    store: &bookclerk_library::LibraryStore,
    changed: bool,
    theme: Option<&AvailableTheme>,
) {
    if !changed {
        return;
    }
    let detail = json!({
        "plugin_key": theme.map(|theme| &theme.plugin_key),
        "version": theme.map(|theme| &theme.version),
    })
    .to_string();
    let _ = store
        .insert_security_audit_event("operator", "library_theme", Some(&detail))
        .await;
}
