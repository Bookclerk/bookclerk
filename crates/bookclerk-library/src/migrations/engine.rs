//! Shared apply engine for namespaced host-owned [`super::MigrationPlan`]s.
//!
//! Host library frozen steps and Bookclerk binding bootstrap persist
//! [`crate::SchemaState`] in `bookclerk_schema_migrations` keyed by namespace.
//! Plugin-owned binding evolution uses [`super::plugin`] (opaque IDs and
//! `bookclerk_plugin_migrations`), not this numeric engine.

use std::time::Duration;

use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, ExecuteRequest, SqlTypeEnv, TypedDbStatement,
};
use sea_orm::DatabaseConnection;

use super::plan::{
    frozen_marker_delete_sql, frozen_marker_sql, schema_slot_key, sql_string_literal,
    MigrationPlan, MigrationStep, PlanOp,
};
use crate::error::{LibraryError, Result};
use crate::host_schema::{current_schema_state_in, ensure_schema_migrations};
use crate::schema_state::SchemaState;
use crate::sql_plan::execute_typed_on_binding;

/// Timing label for shared schema apply (not an adapter identity).
const SCHEMA_TXN_TIMING: &str = "schema_txn";

/// Whether [`apply_migration_plan`] / [`downgrade_migration_plan`] is walking up or down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyDirection {
    /// Forward upgrade (installed plan newer than stored state).
    Upgrade,
    /// Explicit downgrade (every traversed step must have `down`).
    Downgrade,
}

/// Applies remaining frozen steps in `plan` for `plan.namespace`.
///
/// Takes the portable `schema:{namespace}` serialization slot, re-reads
/// durable state, and applies each missing step plus its marker as one
/// atomic [`ExecuteRequest`]. Matching version+checksum after an ambiguous
/// completion is success. Absent marker retries the same step.
/// Contradictory checksum/version fails closed. Constraint/type failures
/// are not retries.
///
/// Stored frozen state newer than this plan, or a checksum that is not in
/// the installed plan, fails closed. Empty plan: uninitialized is a no-op;
/// any stored frozen/unreleased rows fail closed.
///
/// Does **not** run as part of destructive restore. Restore writes captured
/// ledger rows; a later ordinary open walks forward.
///
/// # Errors
///
/// Returns [`LibraryError::Schema`] when the ledger is contradictory, the
/// installed plan cannot understand stored state, or apply exhausts retries.
pub async fn apply_migration_plan(
    db: &DatabaseConnection,
    plan: &MigrationPlan,
) -> Result<SchemaState> {
    ensure_schema_migrations(db).await?;
    lock_schema_slot(db, &plan.namespace).await?;
    let state = current_schema_state_in(db, &plan.namespace).await?;
    let remaining = forward_steps(plan, &state)?;
    for step in remaining {
        apply_one_frozen_step(db, plan, step, ApplyDirection::Upgrade).await?;
    }
    current_schema_state_in(db, &plan.namespace).await
}

/// Explicit downgrade of `plan.namespace` toward `to_version` (0 = fully reverse).
///
/// Never runs on ordinary open. Every traversed step must have a proven `down`;
/// otherwise this fails closed and the operator must restore a recovery point.
/// An older plugin binary must not call this implicitly.
///
/// # Errors
///
/// Returns when stored state is not frozen, a step is irreversible, or apply fails.
pub async fn downgrade_migration_plan(
    db: &DatabaseConnection,
    plan: &MigrationPlan,
    to_version: i64,
) -> Result<SchemaState> {
    if to_version < 0 {
        return Err(LibraryError::Schema(
            "cannot downgrade to a negative schema version".into(),
        ));
    }
    ensure_schema_migrations(db).await?;
    lock_schema_slot(db, &plan.namespace).await?;
    let state = current_schema_state_in(db, &plan.namespace).await?;
    let downs = reverse_steps(plan, &state, to_version)?;
    for step in downs {
        apply_one_frozen_step(db, plan, step, ApplyDirection::Downgrade).await?;
    }
    current_schema_state_in(db, &plan.namespace).await
}

/// True when a binding session's expected host schema still matches durable state.
///
/// # Errors
///
/// Returns when `observed` is a newer frozen revision, a different checksum,
/// or a different discriminant than `expected`.
pub fn schema_session_matches(expected: &SchemaState, observed: &SchemaState) -> Result<()> {
    if expected == observed {
        return Ok(());
    }
    Err(LibraryError::Schema(format!(
        "binding schema advanced under this session (expected {}, found {}); \
         reopen the binding",
        expected.display(),
        observed.display()
    )))
}

/// Remaining forward apply batches for `plan` given durable `state`.
///
/// Each inner `Vec` is one atomic unit (slot lock, ops, marker). Used by the
/// RPC binding path that cannot run SeaORM [`apply_migration_plan`].
///
/// # Errors
///
/// Returns when stored state cannot be understood by `plan`.
pub fn remaining_upgrade_batches(
    plan: &MigrationPlan,
    state: &SchemaState,
) -> Result<Vec<Vec<String>>> {
    Ok(forward_steps(plan, state)?
        .into_iter()
        .map(|step| upgrade_statements(&plan.namespace, step))
        .collect())
}

/// Frozen steps still needed to bring `state` up to `plan`.
pub fn forward_steps<'a>(
    plan: &'a MigrationPlan,
    state: &SchemaState,
) -> Result<Vec<&'a MigrationStep>> {
    match state {
        SchemaState::Uninitialized => {
            if plan.steps.is_empty() {
                return Ok(Vec::new());
            }
            Ok(plan.steps.iter().collect())
        }
        SchemaState::Unreleased {
            base_version,
            checksum,
        } => Err(LibraryError::Schema(format!(
            "namespace `{}` is unreleased@base{base_version}+{checksum}; \
             plugin migration plans are frozen steps and will not reshape \
             an unreleased ledger — restore or drop the binding",
            plan.namespace
        ))),
        SchemaState::Frozen { version, checksum } => {
            if plan.steps.is_empty() {
                return Err(LibraryError::Schema(format!(
                    "namespace `{}` is frozen@{version}+{checksum} but the installed \
                     plan has no frozen steps; run a plugin that understands this \
                     schema, or restore a backup",
                    plan.namespace
                )));
            }
            let max = plan.max_version();
            if *version > max {
                return Err(LibraryError::Schema(format!(
                    "namespace `{}` is frozen@{version}+{checksum}, newer than the \
                     installed plan (ends at {max}); upgrade the plugin or restore \
                     a backup captured before that freeze",
                    plan.namespace
                )));
            }
            let Some(applied) = plan.step(*version) else {
                return Err(LibraryError::Schema(format!(
                    "namespace `{}` frozen version {version} is not in the installed plan",
                    plan.namespace
                )));
            };
            let expected = applied.checksum();
            if checksum != &expected {
                return Err(LibraryError::Schema(format!(
                    "namespace `{}` frozen@{version} checksum {checksum} does not match \
                     installed plan ({expected})",
                    plan.namespace
                )));
            }
            Ok(plan.steps.iter().filter(|s| s.version > *version).collect())
        }
    }
}

/// Frozen steps to reverse from `state` down through versions above `to_version`.
pub fn reverse_steps<'a>(
    plan: &'a MigrationPlan,
    state: &SchemaState,
    to_version: i64,
) -> Result<Vec<&'a MigrationStep>> {
    let SchemaState::Frozen { version, checksum } = state else {
        return Err(LibraryError::Schema(format!(
            "namespace `{}` is {}; explicit downgrade requires frozen host schema",
            plan.namespace,
            state.display()
        )));
    };
    let Some(applied) = plan.step(*version) else {
        return Err(LibraryError::Schema(format!(
            "namespace `{}` frozen version {version} is not in the installed plan; restore a backup",
            plan.namespace
        )));
    };
    if checksum != &applied.checksum() {
        return Err(LibraryError::Schema(format!(
            "namespace `{}` frozen@{version} checksum {checksum} does not match \
             installed plan ({})",
            plan.namespace,
            applied.checksum()
        )));
    }
    let mut downs: Vec<&'a MigrationStep> = plan
        .steps
        .iter()
        .filter(|step| step.version > to_version && step.version <= *version)
        .collect();
    downs.reverse();
    for step in &downs {
        if step.down.is_none() {
            return Err(LibraryError::Schema(format!(
                "namespace `{}` version {} has no validated down; restore a \
                 compatible recovery point instead of downgrading",
                plan.namespace, step.version
            )));
        }
    }
    Ok(downs)
}

/// Applies one frozen step (ops + marker) as a retried atomic unit.
async fn apply_one_frozen_step(
    db: &DatabaseConnection,
    plan: &MigrationPlan,
    step: &MigrationStep,
    direction: ApplyDirection,
) -> Result<()> {
    let expected = match direction {
        ApplyDirection::Upgrade => SchemaState::Frozen {
            version: step.version,
            checksum: step.checksum(),
        },
        ApplyDirection::Downgrade => {
            if step.version <= 1 {
                SchemaState::Uninitialized
            } else {
                let prev = step.version - 1;
                let Some(prev_step) = plan.step(prev) else {
                    return Err(LibraryError::Schema(format!(
                        "namespace `{}` downgrade from {} is missing version {prev}",
                        plan.namespace, step.version
                    )));
                };
                SchemaState::Frozen {
                    version: prev,
                    checksum: prev_step.checksum(),
                }
            }
        }
    };
    let stmts = match direction {
        ApplyDirection::Upgrade => upgrade_statements(&plan.namespace, step),
        ApplyDirection::Downgrade => downgrade_statements(&plan.namespace, step),
    };
    let mut delay_ms = 20u64;
    for attempt in 0..8 {
        match current_schema_state_in(db, &plan.namespace).await {
            Ok(state) if schema_states_equivalent(&state, &expected) => return Ok(()),
            Ok(_) | Err(_) => {}
        }
        match run_atomic_ddl(
            db,
            &format!(
                "schema-{}-{}-{}",
                plan.namespace,
                match direction {
                    ApplyDirection::Upgrade => "up",
                    ApplyDirection::Downgrade => "down",
                },
                step.version
            ),
            stmts.clone(),
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(err) => match current_schema_state_in(db, &plan.namespace).await {
                Ok(state) if schema_states_equivalent(&state, &expected) => return Ok(()),
                Ok(SchemaState::Uninitialized) | Ok(SchemaState::Frozen { .. })
                    if attempt + 1 < 8 && err.is_schema_apply_retryable() =>
                {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    delay_ms = delay_ms.saturating_mul(2).min(250);
                    continue;
                }
                Ok(other) => {
                    if !err.is_schema_apply_retryable() {
                        return Err(err);
                    }
                    return Err(LibraryError::Schema(format!(
                        "namespace `{}` schema apply left contradictory state {} \
                         (wanted {}); {err}",
                        plan.namespace,
                        other.display(),
                        expected.display()
                    )));
                }
                Err(_) => {
                    if attempt + 1 < 8 && err.is_schema_apply_retryable() {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        delay_ms = delay_ms.saturating_mul(2).min(250);
                        continue;
                    }
                    return Err(err);
                }
            },
        }
    }
    match current_schema_state_in(db, &plan.namespace).await {
        Ok(state) if schema_states_equivalent(&state, &expected) => Ok(()),
        Ok(state) => Err(LibraryError::Schema(format!(
            "namespace `{}` schema apply exhausted retries; durable state is {}",
            plan.namespace,
            state.display()
        ))),
        Err(err) => Err(err),
    }
}

/// Equality helper so match guards can name the comparison.
fn schema_states_equivalent(left: &SchemaState, right: &SchemaState) -> bool {
    left == right
}

/// Slot lock, up ops, and frozen marker for one upgrade unit.
fn upgrade_statements(namespace: &str, step: &MigrationStep) -> Vec<String> {
    let mut stmts = slot_lock_sql(namespace);
    stmts.extend(step.up.iter().map(|op| op.sql().to_string()));
    stmts.push(frozen_marker_sql(namespace, step.version, &step.checksum()));
    stmts
}

/// Slot lock, down ops, and frozen-marker delete for one downgrade unit.
fn downgrade_statements(namespace: &str, step: &MigrationStep) -> Vec<String> {
    let mut stmts = slot_lock_sql(namespace);
    if let Some(down) = &step.down {
        stmts.extend(down.iter().map(PlanOp::sql).map(str::to_string));
    }
    stmts.push(frozen_marker_delete_sql(namespace, step.version));
    stmts
}

/// Portable insert-or-ignore + bump for `schema:{namespace}`.
pub fn slot_lock_sql(namespace: &str) -> Vec<String> {
    let key = sql_string_literal(&schema_slot_key(namespace));
    vec![
        format!(
            "INSERT OR IGNORE INTO bookclerk_slots (slot_key, bump) \
             VALUES ({key}, 0)"
        ),
        format!("UPDATE bookclerk_slots SET bump = bump + 1 WHERE slot_key = {key}"),
    ]
}

/// Takes the `schema:{namespace}` serialization slot before walking steps.
async fn lock_schema_slot(db: &DatabaseConnection, namespace: &str) -> Result<()> {
    let mut delay_ms = 20u64;
    for attempt in 0..8 {
        match run_atomic_ddl(
            db,
            &format!("schema-lock-{namespace}"),
            slot_lock_sql(namespace),
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(err) => {
                let msg = err.to_string().to_ascii_lowercase();
                if msg.contains("bookclerk_slots")
                    && (msg.contains("no such table")
                        || msg.contains("does not exist")
                        || msg.contains("no such relation"))
                {
                    return Err(LibraryError::Schema(format!(
                        "schema apply for namespace `{namespace}` requires bookclerk_slots \
                         (apply binding bootstrap first): {err}"
                    )));
                }
                if err.is_schema_apply_retryable() && attempt + 1 < 8 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    delay_ms = delay_ms.saturating_mul(2).min(250);
                    continue;
                }
                return Err(err);
            }
        }
    }
    Err(LibraryError::Schema(format!(
        "schema apply for namespace `{namespace}` exhausted slot-lock retries"
    )))
}

/// Runs `stmts` as one typed atomic on the binding catalog (no host type env).
async fn run_atomic_ddl(
    db: &DatabaseConnection,
    operation_id: &str,
    stmts: Vec<String>,
) -> Result<()> {
    if stmts.is_empty() {
        return Ok(());
    }
    let req = ExecuteRequest {
        operation_id: operation_id.to_string(),
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: stmts
            .into_iter()
            .map(|sql| TypedDbStatement {
                sql,
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: Vec::new(),
            })
            .collect(),
    };
    execute_typed_on_binding(db, &req, SCHEMA_TXN_TIMING, 0, &SqlTypeEnv::new()).await?;
    Ok(())
}
