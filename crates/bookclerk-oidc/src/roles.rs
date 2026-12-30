//! The role and group names a provider's answers give, for role mapping.

use serde_json::Value;

/// Gathers role/group strings from userinfo, id_token, and Keycloak `realm_access.roles`.
///
/// # Arguments
///
/// * `verified_claims` - Claims of the verified ID token, when there is one.
/// * `userinfo` - The provider's userinfo answer, or `null`.
/// * `claim` - The top-level claim the operator set as the groups claim.
#[must_use]
pub fn collect_role_claims(
    verified_claims: Option<&Value>,
    userinfo: &Value,
    claim: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    push_claim_values(userinfo.get(claim), &mut out);
    if let Some(claims) = verified_claims {
        push_claim_values(claims.get(claim), &mut out);
        if let Some(roles @ Value::Array(_)) = claims.pointer("/realm_access/roles") {
            push_claim_values(Some(roles), &mut out);
        }
    }
    out
}

/// Appends a string or string-array claim onto the role-mapping input.
fn push_claim_values(value: Option<&Value>, out: &mut Vec<String>) {
    match value {
        Some(Value::String(s)) => out.push(s.clone()),
        Some(Value::Array(arr)) => {
            out.extend(arr.iter().filter_map(Value::as_str).map(str::to_string));
        }
        _ => {}
    }
}
