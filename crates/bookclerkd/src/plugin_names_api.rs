//! `GET /api/plugins/names`: what the web app calls each plugin that a job,
//! a delivery or a stored record names by its key.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use bookclerkd_core::plugin_names::PluginNames;
use serde::Serialize;

use crate::api::AppState;

/// Body of `GET /api/plugins/names`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PluginNamesResponse {
    /// Names by what a record may refer to the plugin by: its plugin key,
    /// its id, or the id of one of its instances.
    #[schema(example = json!({"audible": "Audible", "path:file:///opt/bookclerk/plugins/audible": "Audible"}))]
    names: BTreeMap<String, String>,
}

/// Lists the names of the plugins installed into the library or in this
/// node's plugin folders, to show in place of the plugin keys and instance
/// ids that jobs, deliveries and observability records carry. An uninstalled
/// plugin keeps the name of its last version. A plugin that is only in
/// another node's folders has no entry for its key.
#[utoipa::path(
    get,
    path = "/api/plugins/names",
    responses(
        (status = 200, description = "Every installed plugin's name.", body = PluginNamesResponse),
    ),
)]
pub(crate) async fn get_plugin_names(
    State(state): State<Arc<AppState>>,
) -> Json<PluginNamesResponse> {
    let library = state.library_snapshot().await;
    Json(PluginNamesResponse {
        names: PluginNames::load(&state, &library).await.into_map(),
    })
}
