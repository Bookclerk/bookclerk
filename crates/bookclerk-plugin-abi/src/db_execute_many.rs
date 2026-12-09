//! Execute-many statements (BookclerkSQL v2, `DbStatement.parameterSets`).
//!
//! An execute-many statement is one canonical statement with several rows of
//! binds. It runs once per bind set, in order, inside the batch's
//! transaction, and means exactly what that many consecutive statements
//! with the same SQL would mean: the result sums `rowsAffected` and
//! concatenates returned rows in set order. It takes one statement slot of
//! `maxStatements`, so a write of thousands of rows fits one request.
//!
//! The host type-checks and authorizes the SQL once. Every set must bind the
//! same type at each position (a NULL fits any position), so the one proof
//! covers every set; each set is still held to `maxBinds`,
//! `maxPayloadBytes` and the other per-statement caps. An adapter may lower
//! a qualifying `INSERT` to fewer physical statements (it advertises
//! `bulkInsert`), or run the prepared statement once per set. See
//! `docs/plugins/sql-contract/v2.md#execute-many`.

use crate::db_execute::{DbCapabilities, DbPlanStatementKind, TypedDbStatement};
use crate::{DbValue, LimitExceeded, PluginError, Result};

/// Fewest parameter sets a BookclerkSQL v2 adapter accepts in one
/// execute-many statement. Enforced once v2 is switched on; until then an
/// adapter may advertise `0` (no execute-many).
pub const HOST_MIN_PARAMETER_SETS: u32 = 1_000;

/// Parameter sets the first-party SQLite and PostgreSQL adapters accept in
/// one execute-many statement. `maxRequestBytes` usually binds first.
pub const FIRST_PARTY_MAX_PARAMETER_SETS: u32 = 10_000;

impl TypedDbStatement {
    /// True when the statement carries parameter sets (execute-many).
    #[must_use]
    pub fn is_execute_many(&self) -> bool {
        !self.parameter_sets.is_empty()
    }

    /// Bind rows the statement runs with: each parameter set of an
    /// execute-many statement, or its one `parameters` list otherwise.
    #[must_use]
    pub fn bind_sets(&self) -> Vec<&[DbValue]> {
        if self.is_execute_many() {
            self.parameter_sets.iter().map(Vec::as_slice).collect()
        } else {
            vec![self.parameters.as_slice()]
        }
    }

    /// Number of times the statement runs: its set count, or 1.
    #[must_use]
    pub fn run_count(&self) -> usize {
        self.parameter_sets.len().max(1)
    }

    /// One ordinary statement per bind set, in order: what an execute-many
    /// statement means. An ordinary statement expands to itself.
    #[must_use]
    pub fn expand_sets(&self) -> Vec<TypedDbStatement> {
        if !self.is_execute_many() {
            return vec![self.clone()];
        }
        self.parameter_sets
            .iter()
            .map(|set| TypedDbStatement {
                parameters: set.clone(),
                parameter_sets: Vec::new(),
                ..self.clone()
            })
            .collect()
    }
}

/// Checks the shape of an execute-many statement: no `parameters` beside
/// the sets, a statement kind that writes, every set the same width, and the
/// same bind type at each position across sets (NULL fits any).
///
/// An ordinary statement passes unchanged.
///
/// # Arguments
///
/// * `index` - The statement's position in its batch, for error text.
/// * `stmt` - The statement to check.
///
/// # Errors
///
/// Returns [`PluginError::invalid_params`] when the shape is wrong.
pub fn validate_execute_many_shape(index: usize, stmt: &TypedDbStatement) -> Result<()> {
    if !stmt.is_execute_many() {
        return Ok(());
    }
    if !stmt.parameters.is_empty() {
        return Err(PluginError::invalid_params(format!(
            "statement {index} carries both parameters and parameterSets"
        )));
    }
    if matches!(stmt.kind, DbPlanStatementKind::Select) {
        return Err(PluginError::invalid_params(format!(
            "statement {index} is a SELECT; parameterSets is for INSERT, UPDATE and DELETE"
        )));
    }
    let width = stmt.parameter_sets[0].len();
    for (set_index, set) in stmt.parameter_sets.iter().enumerate() {
        if set.len() != width {
            return Err(PluginError::invalid_params(format!(
                "statement {index} parameter set {set_index} has {} bind(s), set 0 has {width}",
                set.len()
            )));
        }
    }
    bind_type_template(index, stmt).map(|_| ())
}

/// The binds a type checker sees for a statement: its `parameters`, or for
/// an execute-many statement one representative per position (the first
/// non-NULL value in that column of sets, else the first value).
///
/// # Arguments
///
/// * `index` - The statement's position in its batch, for error text.
/// * `stmt` - The statement whose binds are typed.
///
/// # Errors
///
/// Returns [`PluginError::invalid_params`] when two sets bind different
/// non-NULL types at one position, or a set has the wrong width.
pub fn bind_type_template(index: usize, stmt: &TypedDbStatement) -> Result<Vec<DbValue>> {
    if !stmt.is_execute_many() {
        return Ok(stmt.parameters.clone());
    }
    let width = stmt.parameter_sets[0].len();
    let mut template: Vec<DbValue> = stmt.parameter_sets[0].clone();
    for (set_index, set) in stmt.parameter_sets.iter().enumerate().skip(1) {
        if set.len() != width {
            return Err(PluginError::invalid_params(format!(
                "statement {index} parameter set {set_index} has {} bind(s), set 0 has {width}",
                set.len()
            )));
        }
        for (position, value) in set.iter().enumerate() {
            let seen = &template[position];
            match (bind_class(seen), bind_class(value)) {
                (None, Some(_)) => template[position] = value.clone(),
                (Some(a), Some(b)) if a != b => {
                    return Err(PluginError::invalid_params(format!(
                        "statement {index} parameter set {set_index} binds {b} at position {position}, an earlier set binds {a}; every set binds one type per position (or NULL)"
                    )));
                }
                _ => {}
            }
        }
    }
    Ok(template)
}

/// Folds one more bind row into a running type template (see
/// [`bind_type_template`]) when it is compatible: the same width, and at
/// each position the same type or a NULL on either side.
///
/// # Arguments
///
/// * `template` - One representative bind per position, updated in place
///   when `row` fills a position that so far held only untyped NULLs.
/// * `row` - The candidate set.
///
/// # Returns
///
/// `true` when `row` may join the same execute-many statement; the template
/// is unchanged when it may not.
#[must_use]
pub fn merge_bind_template(template: &mut [DbValue], row: &[DbValue]) -> bool {
    if template.len() != row.len() {
        return false;
    }
    let compatible =
        template.iter().zip(row).all(
            |(seen, value)| match (bind_class(seen), bind_class(value)) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            },
        );
    if compatible {
        for (seen, value) in template.iter_mut().zip(row) {
            if bind_class(seen).is_none() && bind_class(value).is_some() {
                *seen = value.clone();
            }
        }
    }
    compatible
}

/// The type a bind contributes to type checking, or `None` for an untyped
/// NULL, which fits any position.
fn bind_class(value: &DbValue) -> Option<&'static str> {
    use crate::DbType;
    match value {
        DbValue::Int64(_) | DbValue::Null(DbType::Int64) => Some("INTEGER"),
        DbValue::Float64(_) | DbValue::Null(DbType::Float64) => Some("REAL"),
        DbValue::Text(_) | DbValue::Null(DbType::Text) => Some("TEXT"),
        DbValue::Bytes(_) | DbValue::Null(DbType::Bytes) => Some("BLOB"),
        DbValue::Boolean(_) | DbValue::Null(DbType::Bool) => Some("BOOLEAN"),
        DbValue::Null(DbType::Unspecified) => None,
    }
}

impl DbCapabilities {
    /// True when the adapter takes execute-many statements.
    #[must_use]
    pub fn supports_execute_many(&self) -> bool {
        self.max_parameter_sets != 0
    }

    /// Holds an execute-many statement to `maxParameterSets`.
    ///
    /// # Errors
    ///
    /// Returns a typed `limit_exceeded` error (`maxParameterSets`) when the
    /// statement carries more sets than the adapter accepts, or any sets at
    /// all when it advertises none.
    pub fn admit_parameter_sets(&self, stmt: &TypedDbStatement) -> Result<()> {
        if !stmt.is_execute_many() {
            return Ok(());
        }
        let n = u32::try_from(stmt.parameter_sets.len()).unwrap_or(u32::MAX);
        if n > self.max_parameter_sets {
            return Err(PluginError::limit_exceeded(LimitExceeded::new(
                "maxParameterSets",
                u64::from(self.max_parameter_sets),
                u64::from(n),
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{DbResultSelection, DbType};

    fn many(sets: Vec<Vec<DbValue>>) -> TypedDbStatement {
        TypedDbStatement {
            sql: "INSERT INTO t (a, b) VALUES (?, ?)".into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::AffectedRows,
            parameter_sets: sets,
        }
    }

    #[test]
    fn an_ordinary_statement_runs_once_with_its_parameters() {
        let mut stmt = many(Vec::new());
        stmt.parameters = vec![DbValue::Int64(1), DbValue::Int64(2)];
        assert!(!stmt.is_execute_many());
        assert_eq!(stmt.run_count(), 1);
        assert_eq!(stmt.bind_sets(), vec![stmt.parameters.as_slice()]);
        assert_eq!(stmt.expand_sets(), vec![stmt.clone()]);
        validate_execute_many_shape(0, &stmt).unwrap();
    }

    #[test]
    fn sets_expand_to_one_statement_each_in_order() {
        let stmt = many(vec![
            vec![DbValue::Int64(1), DbValue::Text("a".into())],
            vec![DbValue::Int64(2), DbValue::Text("b".into())],
        ]);
        let expanded = stmt.expand_sets();
        assert_eq!(expanded.len(), 2);
        assert_eq!(expanded[1].parameters, stmt.parameter_sets[1]);
        assert!(expanded.iter().all(|s| !s.is_execute_many()));
        assert_eq!(stmt.run_count(), 2);
    }

    #[test]
    fn nulls_fit_any_position_and_fill_the_template() {
        let stmt = many(vec![
            vec![
                DbValue::Null(DbType::Unspecified),
                DbValue::Text("a".into()),
            ],
            vec![DbValue::Int64(2), DbValue::Null(DbType::Text)],
        ]);
        validate_execute_many_shape(0, &stmt).unwrap();
        let template = bind_type_template(0, &stmt).unwrap();
        assert_eq!(template[0], DbValue::Int64(2));
        assert_eq!(template[1], DbValue::Text("a".into()));
    }

    #[test]
    fn mixed_types_widths_selects_and_extra_parameters_are_refused() {
        let mixed = many(vec![
            vec![DbValue::Int64(1), DbValue::Text("a".into())],
            vec![DbValue::Float64(1.5), DbValue::Text("b".into())],
        ]);
        let err = validate_execute_many_shape(3, &mixed).unwrap_err();
        assert!(err
            .message
            .contains("statement 3 parameter set 1 binds REAL at position 0"));

        let ragged = many(vec![vec![DbValue::Int64(1)], vec![]]);
        assert!(validate_execute_many_shape(0, &ragged)
            .unwrap_err()
            .message
            .contains("has 0 bind(s)"));

        let mut select = many(vec![vec![DbValue::Int64(1), DbValue::Int64(2)]]);
        select.kind = DbPlanStatementKind::Select;
        assert!(validate_execute_many_shape(0, &select)
            .unwrap_err()
            .message
            .contains("SELECT"));

        let mut both = many(vec![vec![DbValue::Int64(1), DbValue::Int64(2)]]);
        both.parameters = vec![DbValue::Int64(1)];
        assert!(validate_execute_many_shape(0, &both)
            .unwrap_err()
            .message
            .contains("both parameters and parameterSets"));
    }

    #[test]
    fn a_running_template_admits_only_compatible_rows() {
        let mut template = vec![DbValue::Null(DbType::Unspecified), DbValue::Int64(1)];
        assert!(merge_bind_template(
            &mut template,
            &[DbValue::Text("a".into()), DbValue::Null(DbType::Int64)]
        ));
        assert_eq!(template[0], DbValue::Text("a".into()));
        assert!(!merge_bind_template(
            &mut template,
            &[DbValue::Int64(2), DbValue::Int64(2)]
        ));
        assert!(!merge_bind_template(&mut template, &[DbValue::Int64(2)]));
        assert_eq!(template[0], DbValue::Text("a".into()));
    }

    #[test]
    fn set_count_is_held_to_the_advertisement() {
        let stmt = many(vec![vec![DbValue::Int64(1), DbValue::Int64(2)]; 3]);
        let mut caps = DbCapabilities::advertised_sqlite();
        caps.admit_parameter_sets(&stmt).unwrap();
        caps.max_parameter_sets = 2;
        let err = caps.admit_parameter_sets(&stmt).unwrap_err();
        let limit = err.limit().expect("typed limit");
        assert_eq!(limit.limit, "maxParameterSets");
        assert_eq!((limit.cap, limit.used), (2, 3));
        caps.max_parameter_sets = 0;
        assert!(!caps.supports_execute_many());
        assert!(caps.admit_parameter_sets(&stmt).is_err());
    }
}
