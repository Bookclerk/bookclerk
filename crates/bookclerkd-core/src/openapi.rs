//! The OpenAPI pieces route handlers name: who a route group admits
//! ([`Access`]), the route group types, and shared schemas such as
//! [`BinaryBody`]. The document itself is assembled in the daemon.

use std::sync::Arc;

use utoipa::openapi::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use crate::api::AppState;

/// Security scheme: the operator token as `Authorization: Bearer <token>`.
#[doc(hidden)]
pub const OPERATOR_TOKEN: &str = "operatorToken";

/// Security scheme: the operator's browser session cookie.
#[doc(hidden)]
pub const OPERATOR_SESSION: &str = "operatorSession";

/// Security scheme: a library user's (portal) browser session cookie.
#[doc(hidden)]
pub const PORTAL_SESSION: &str = "portalSession";

/// Security scheme: a node's signed `Authorization: Bookclerk-Node …` header.
#[doc(hidden)]
pub const NODE_SIGNATURE: &str = "nodeSignature";

/// Security scheme: an upload grant's `Authorization: Bookclerk-Upload …` header.
#[doc(hidden)]
pub const UPLOAD_TOKEN: &str = "uploadToken";

/// Security scheme: a copy grant's `Authorization: Bookclerk-Copy …` header.
#[doc(hidden)]
pub const COPY_TOKEN: &str = "copyToken";

/// Security scheme: an access token this daemon issued as an OIDC provider.
#[doc(hidden)]
pub const OIDC_ACCESS_TOKEN: &str = "oidcAccessToken";

/// Security scheme: a library card (a library card), as
/// `Authorization: Bookclerk-Clerk <token>`.
#[doc(hidden)]
pub const CLERK_TOKEN: &str = "clerkToken";

/// Security scheme: a player card's access token (`/player`), as
/// `Authorization: Bearer <token>` or `?token=<token>`.
#[doc(hidden)]
pub const PLAYER_TOKEN: &str = "playerToken";

/// Who a route group admits, as enforced by its auth layer.
///
/// The variants mirror the `require_*` middleware in [`crate::auth`]; the
/// document states each as security requirements plus an `x-bookclerk-access`
/// extension with the role rule in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// No auth layer. The handler checks what it needs (a session, a
    /// signed request, a form secret) and says so in its description.
    Public,
    /// `require_operator_auth`: the operator token or session only.
    Operator,
    /// `require_operator_or_administrator_auth`: the operator, or a user
    /// with the Administrator role or above.
    OperatorOrAdministrator,
    /// `require_operator_or_owner_auth`: the operator, or an Owner.
    OperatorOrOwner,
    /// `require_operator_or_node_owner_auth`: the operator, or a user who
    /// owns at least one node.
    OperatorOrNodeOwner,
    /// `require_operator_or_user_auth`: the operator, or any signed-in user.
    OperatorOrUser,
    /// `require_operator_or_portal_auth`: the operator, or any portal session.
    OperatorOrPortal,
    /// `crate::player::admit_player_card`: a player card's access token
    /// only; no session, cookie or operator token.
    Player,
}

impl Access {
    /// True when the layer resolves a library user's session and so refuses
    /// a user who still has to enroll a second factor
    /// ([`crate::totp::enrollment_blocks`]) before the handler runs: every
    /// layer but the public and operator-only ones.
    pub fn gates_enrollment(self) -> bool {
        match self {
            // The player layer refuses an unenrolled patron itself, with
            // the plain-text answer apps read (stated in its refusals).
            Access::Public | Access::Operator | Access::Player => false,
            Access::OperatorOrAdministrator
            | Access::OperatorOrOwner
            | Access::OperatorOrNodeOwner
            | Access::OperatorOrUser
            | Access::OperatorOrPortal => true,
        }
    }

    /// The security schemes any one of which satisfies the layer.
    ///
    /// # Returns
    ///
    /// Scheme names from `security_schemes`; empty for [`Access::Public`].
    pub fn schemes(self) -> &'static [&'static str] {
        match self {
            Access::Public => &[],
            Access::Operator => &[OPERATOR_TOKEN, OPERATOR_SESSION],
            Access::OperatorOrAdministrator
            | Access::OperatorOrOwner
            | Access::OperatorOrNodeOwner
            | Access::OperatorOrUser => &[OPERATOR_TOKEN, OPERATOR_SESSION, PORTAL_SESSION],
            Access::OperatorOrPortal => &[
                OPERATOR_TOKEN,
                OPERATOR_SESSION,
                PORTAL_SESSION,
                CLERK_TOKEN,
            ],
            Access::Player => &[PLAYER_TOKEN],
        }
    }

    /// The role rule in words, for the `x-bookclerk-access` extension.
    ///
    /// # Returns
    ///
    /// One sentence naming who may call the route.
    pub fn rule(self) -> &'static str {
        match self {
            Access::Public => {
                "No auth layer. Routes that need a caller say so in `security`; the handler checks it."
            }
            Access::Operator => "The operator (token or session) only.",
            Access::OperatorOrAdministrator => {
                "The operator, or a signed-in Administrator, Owner or user allowed to acquire."
            }
            Access::OperatorOrOwner => "The operator, or a signed-in Owner.",
            Access::OperatorOrNodeOwner => {
                "The operator, a signed-in Owner or Administrator, or a Member who owns at least one node."
            }
            Access::OperatorOrUser => "The operator, or any signed-in user.",
            Access::OperatorOrPortal => {
                "The operator, or any library session, including a library card (refused with 403 `transport_insecure` off loopback without TLS, or `clerk_sign_in_unavailable` where remote installs are not served)."
            }
            Access::Player => {
                "A player card's access token only (`/player/login`, `/player/auth/refresh` or the browser sign-in), from a signed-in, active patron; what the patron's scope hides answers 404."
            }
        }
    }
}

/// The `x-bookclerk-access` rule of a route whose handler admits only the
/// operator, Owners and Administrators, behind a layer that admits more
/// callers.
///
/// A route declares it as an extension of its `#[utoipa::path]`
/// (`extensions(("x-bookclerk-access" = json!(…)))`), and the document keeps
/// it in place of the group's [`Access::rule`].
pub const ADMINISTRATORS_RULE: &str = "The operator, or a signed-in Owner or Administrator.";

/// [`ADMINISTRATORS_RULE`] for a route that also reads one of the
/// Administrator's switches.
pub const SWITCHED_ADMINISTRATORS_RULE: &str =
    "The operator, a signed-in Owner, or a signed-in Administrator whose switch for it is on.";

/// A route group the daemon serves under the root, before state and auth.
#[doc(hidden)]
pub struct RouteGroup {
    /// The group's routes, each registered from its `#[utoipa::path]`.
    pub routes: OpenApiRouter<Arc<AppState>>,
    /// Who the group's auth layer admits.
    pub access: Access,
}

impl RouteGroup {
    /// Pairs routes with their access.
    ///
    /// # Arguments
    ///
    /// * `routes` - The group's routes.
    /// * `access` - Who may call them.
    ///
    /// # Returns
    ///
    /// The group.
    pub fn new(routes: OpenApiRouter<Arc<AppState>>, access: Access) -> Self {
        Self { routes, access }
    }
}

/// A route group as the document reads it.
#[doc(hidden)]
pub struct DocumentedGroup {
    /// The group's paths and schemas.
    pub openapi: OpenApi,
    /// Who the group's auth layer admits.
    pub access: Access,
    /// Where the group is nested (`""` when merged at the root).
    pub prefix: &'static str,
}

impl DocumentedGroup {
    /// Reads a group's paths.
    ///
    /// # Arguments
    ///
    /// * `router` - The group, without state or layers.
    /// * `access` - Who its auth layer admits.
    ///
    /// # Returns
    ///
    /// The group, merged at the root.
    pub fn new<S: Clone + Send + Sync + 'static>(router: OpenApiRouter<S>, access: Access) -> Self {
        Self {
            openapi: router.into_openapi(),
            access,
            prefix: "",
        }
    }

    /// The same group nested under `prefix`.
    ///
    /// # Arguments
    ///
    /// * `prefix` - Path the group is nested at (`/api/portal`).
    ///
    /// # Returns
    ///
    /// The group.
    pub fn nested(self, prefix: &'static str) -> Self {
        Self { prefix, ..self }
    }
}

/// A request body of raw bytes (a file upload), documented as
/// `type: string, format: binary` so generated clients send the bytes
/// rather than a JSON array.
#[derive(utoipa::ToSchema)]
#[schema(value_type = String, format = Binary)]
pub struct BinaryBody(
    /// The body's bytes.
    #[allow(dead_code)]
    Vec<u8>,
);

/// The schema of a placement's `replicas`: a replica count (0 stops every
/// replica) or `"all"`, as [`bookclerk_control_plane::Replicas`]
/// serializes.
///
/// # Returns
///
/// A `oneOf` of a non-negative integer and the string `all`.
pub fn replicas_schema() -> utoipa::openapi::schema::Schema {
    use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};
    let count = ObjectBuilder::new()
        .schema_type(Type::Integer)
        .minimum(Some(0));
    let all = ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some(["all"]));
    Schema::OneOf(
        OneOfBuilder::new()
            .item(count)
            .item(all)
            .description(Some(
                "A replica count (0 stops every replica) or `\"all\"`.",
            ))
            .build(),
    )
}

/// One setting a plugin declares in its `plugin.toml` `[[settings]]`:
/// its key, value type, default and help text.
//
// This is the OpenAPI mirror of `bookclerk_plugin_abi::SettingSpec`, whose
// crate carries no schema derive. The fields and their serialized names
// match the ABI type; the struct exists only to describe it in the
// document and is never constructed.
#[allow(dead_code)] // Described, never constructed: `SettingSpec` is the wire type.
#[derive(utoipa::ToSchema)]
#[schema(as = SettingSpec)]
#[doc(hidden)]
pub struct SettingSpecDoc {
    /// Setting key (`[a-z][a-z0-9_]*`, at most 64 bytes).
    #[schema(example = "root")]
    key: String,
    /// Operator-facing label; omitted when the key is shown.
    #[schema(example = "Library root")]
    label: Option<String>,
    /// Value type: `string`, `bool`, `integer`, `enum`, `secret` or
    /// `table`.
    #[schema(rename = "type", example = "string")]
    kind: SettingKindDoc,
    /// Allowed values of an `enum` setting; omitted for other kinds.
    values: Option<Vec<SettingValueSpecDoc>>,
    /// Default applied when the instance document has no value; omitted
    /// when there is none.
    #[schema(schema_with = setting_default_schema)]
    default: Option<serde_json::Value>,
    /// True when the instance cannot run without a value; omitted when
    /// false.
    #[schema(example = true)]
    required: Option<bool>,
    /// Help text shown beside the setting; omitted when there is none.
    #[schema(example = "Directory the finished audiobooks are written to.")]
    description: Option<String>,
    /// Columns of a `table` setting, in display order: each a scalar entry
    /// naming one field of every row. Omitted for other kinds.
    #[schema(no_recursion)]
    columns: Option<Vec<SettingSpecDoc>>,
}

/// Value type of a declared plugin setting.
//
// Mirror of `bookclerk_plugin_abi::SettingKind`; see `SettingSpecDoc`.
#[allow(dead_code)] // Described, never constructed: `SettingKind` is the wire type.
#[derive(utoipa::ToSchema)]
#[schema(as = SettingKind, rename_all = "snake_case", example = "string")]
#[doc(hidden)]
pub enum SettingKindDoc {
    /// A UTF-8 string of at most 1024 bytes.
    String,
    /// A boolean.
    Bool,
    /// A 64-bit signed integer.
    Integer,
    /// One of the declared `values`.
    Enum,
    /// A secret stored through the secrets binding, never in the document.
    Secret,
    /// Rows of records: an array of objects keyed by the declared
    /// `columns`.
    Table,
    /// One of the plugin's connected accounts, by account id; empty for
    /// none. Settings lists it with the accounts as choices.
    Account,
}

/// One allowed value of an `enum` setting: the stored id and its label.
//
// Mirror of `bookclerk_plugin_abi::SettingValueSpec`; see `SettingSpecDoc`.
#[allow(dead_code)] // Described, never constructed: `SettingValueSpec` is the wire type.
#[derive(utoipa::ToSchema)]
#[schema(as = SettingValueSpec)]
#[doc(hidden)]
pub struct SettingValueSpecDoc {
    /// Stored value.
    #[schema(example = "sync_missing")]
    id: String,
    /// Operator-facing label; omitted when the id is shown.
    #[schema(example = "Sync missing")]
    label: Option<String>,
}

/// Schema of a declared setting's `default`: any JSON scalar, since the
/// value's type follows the setting's `type`.
fn setting_default_schema() -> utoipa::openapi::schema::Schema {
    use utoipa::openapi::schema::{ObjectBuilder, SchemaType};
    ObjectBuilder::new()
        .schema_type(SchemaType::AnyValue)
        .description(Some(
            "Default applied when the instance document has no value; omitted when there is \
             none. A string, boolean or integer, or for a `table` an array of row objects, as \
             the setting's `type` says.",
        ))
        .examples([serde_json::json!("/srv/audiobooks")])
        .build()
        .into()
}
