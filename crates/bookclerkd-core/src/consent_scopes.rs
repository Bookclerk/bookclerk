//! How the web API shows the consent scopes of a plugin request.

use bookclerk_plugin_host::PluginGrant;

/// One consent scope a plugin asks for, as the consent screens show it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsentScopeView {
    /// The scope's name, sent back to approve it.
    #[schema(example = "activity.progress:read")]
    pub scope: String,
    /// What it allows, as a sentence that starts with a verb.
    #[schema(
        example = "Know which books are started, finished or shelved, and how far along they are"
    )]
    pub sentence: String,
    /// True when it covers what patrons do, or names someone.
    #[schema(example = true)]
    pub sensitive: bool,
    /// True when the plugin cannot run without it.
    #[schema(example = false)]
    pub required: bool,
    /// The scope this one adds who the event is about to; approving it
    /// needs that one too. Absent for a scope that names nobody.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "activity.progress:read")]
    pub extends: Option<String>,
    /// The plugin author's reasons, from `plugin.toml`.
    #[schema(example = json!(["Marks the book finished on your player."]))]
    pub reasons: Vec<String>,
    /// Event types the scope lets through.
    #[schema(example = json!(["progress_finished", "progress_updated"]))]
    pub events: Vec<String>,
}

/// The scopes `request` asks for, in scope order.
///
/// Built from the scopes themselves, so one that arrived without a matching
/// description (from another library's grant) is still shown.
#[must_use]
pub fn consent_scopes(request: &PluginGrant) -> Vec<ConsentScopeView> {
    request
        .scopes
        .iter()
        .map(|scope| {
            let asked = request.scope_requests.iter().find(|r| r.scope == *scope);
            ConsentScopeView {
                scope: scope.to_string(),
                sentence: scope.sentence(),
                sensitive: scope.is_sensitive(),
                required: asked.is_some_and(|r| r.required),
                extends: scope.without_identity().map(|base| base.to_string()),
                reasons: asked.map(|r| r.reasons.clone()).unwrap_or_default(),
                events: asked
                    .map(|r| r.events.iter().cloned().collect())
                    .unwrap_or_default(),
            }
        })
        .collect()
}
