//! `[link_codes]`: the link codes a plugin takes
//! (`docs/adr/plugin-link-codes.md`).
//!
//! A person makes a code in the web app and types it where the plugin serves
//! them. The host announces each code's hash on the plugin's own queue, and
//! the plugin uses the code up with `env.PATRONS.redeemCode`. The table says
//! which kinds of code the plugin takes and what the web app says about them.

use serde::{Deserialize, Serialize};

use crate::scope::ScopeAccess;
use crate::{Error, PluginManifest, Result};

/// Longest `name` of a kind of link code, in Unicode scalar values.
pub const MAX_LINK_CODE_NAME_CHARS: usize = 40;

/// Longest `hint` of a kind of link code, in Unicode scalar values.
pub const MAX_LINK_CODE_HINT_CHARS: usize = 200;

/// `[link_codes]` of `plugin.toml`. At least one kind of code is there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkCodesManifest {
    /// The plugin's queue the host announces each code on, as a JSON
    /// `LinkCodeMade`: one of its `[[queues.consumers]]`.
    pub queue: String,
    /// Codes that link a patron's account elsewhere to them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patron: Option<LinkCodeKindManifest>,
    /// Codes an Administrator makes, that connect something the plugin
    /// serves for everyone, such as a chat server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<LinkCodeKindManifest>,
}

/// What the web app says about one kind of link code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkCodeKindManifest {
    /// What is linked, such as `Discord`: one line of at most
    /// [`MAX_LINK_CODE_NAME_CHARS`] characters.
    pub name: String,
    /// Where to type the code, such as `In Discord, type /link and the
    /// code.`: one line of at most [`MAX_LINK_CODE_HINT_CHARS`] characters.
    pub hint: String,
}

/// Checks that `text` is one line of at most `max` characters.
///
/// # Errors
///
/// Returns an error naming `field` when it does not.
fn one_line(field: &str, text: &str, max: usize) -> Result<()> {
    if text.trim().is_empty() || text.chars().count() > max || text.chars().any(char::is_control) {
        return Err(Error::message(format!(
            "plugin.toml: {field} must be one line of 1 to {max} characters"
        )));
    }
    Ok(())
}

impl LinkCodesManifest {
    /// Checks the table against the rest of its manifest.
    ///
    /// # Errors
    ///
    /// Returns an error for a queue the plugin does not consume, a plugin
    /// that does not ask for `patrons:write`, a table that takes no kind of
    /// code, and a name or hint that is not one short line.
    pub(crate) fn validate(&self, manifest: &PluginManifest) -> Result<()> {
        if !manifest
            .queues
            .consumers
            .iter()
            .any(|consumer| consumer.queue == self.queue)
        {
            return Err(Error::message(format!(
                "plugin.toml: link_codes.queue `{}` must be one of the plugin's \
                 [[queues.consumers]]",
                self.queue
            )));
        }
        let writes = manifest
            .bindings
            .patrons
            .as_ref()
            .is_some_and(|row| row.access.contains(&ScopeAccess::Write));
        if !writes {
            return Err(Error::message(
                "plugin.toml: link_codes needs `[bindings.patrons]` with `write` in `access`",
            ));
        }
        if self.patron.is_none() && self.library.is_none() {
            return Err(Error::message(
                "plugin.toml: link_codes needs `[link_codes.patron]` or `[link_codes.library]`",
            ));
        }
        for (kind, row) in [("patron", &self.patron), ("library", &self.library)] {
            let Some(row) = row else { continue };
            let field = format!("link_codes.{kind}");
            one_line(
                &format!("{field}.name"),
                &row.name,
                MAX_LINK_CODE_NAME_CHARS,
            )?;
            one_line(
                &format!("{field}.hint"),
                &row.hint,
                MAX_LINK_CODE_HINT_CHARS,
            )?;
        }
        Ok(())
    }
}
