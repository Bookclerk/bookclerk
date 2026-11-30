//! `bookclerk users`: the library's people. Today it reads and sets patron
//! scopes, which part of the library a Member sees, member controls,
//! what a Member may do, and Administrator switches, what an
//! Administrator may do, and approves or refuses recoveries without a
//! second factor and sets how long they wait.
//!
//! Reads and writes the library database directly, like `nodes`. The web
//! app's Settings → Users, `GET`/`PUT /api/users/{id}/scope` and
//! `GET`/`PATCH /api/users/{id}/controls` and
//! `GET`/`PATCH /api/users/{id}/admin-controls` change the same records,
//! as do `GET /api/users/recoveries`, `POST /api/users/{id}/recovery/approve`,
//! `DELETE /api/users/{id}/recovery` and `GET`/`PUT /api/auth/recovery-policy`.

use bookclerk_config::Config;
use bookclerk_library::control_plane::{
    assigned_admin_controls, change_admin_control_overrides, change_default_admin_controls,
    default_admin_controls, AdminControl, AdminControls, AdminSwitchChoice, AssignedAdminControls,
    DefaultSwitchChanges, OverrideSwitchChanges,
};
use bookclerk_library::control_plane::{
    assigned_member_controls, assigned_patron_scope, change_default_member_controls,
    change_member_control_overrides_for, default_member_controls, default_patron_scope,
    role_follows_default_controls, role_has_controls, role_is_scoped, set_default_patron_scope,
    set_patron_scope, AssignedControls, ConfigActor, ControlChanges, ControlChoice,
    ControlOverrides, ExplicitContent, MemberControl, MemberControls, PatronScope, RuleEffect,
    ScopeField, ScopeRule,
};
use bookclerk_library::{RecoveryCompletion, RecoveryRefusal, UserRecord, UserRole};
use clap::Subcommand;
use serde_json::json;

use crate::format_out::{emit, OutputFormat};

#[derive(Debug, Subcommand)]
/// `bookclerk users` verbs.
pub enum UsersCommand {
    /// Read or set which part of the library a patron sees.
    Scope {
        #[command(subcommand)]
        /// Scope verb.
        command: ScopeCommand,
    },
    /// Read or set what a patron may do: link store accounts, download,
    /// edit metadata, upload, request books, see prices.
    Controls {
        #[command(subcommand)]
        /// Controls verb.
        command: ControlsCommand,
    },
    /// Read or set what an Administrator may do: manage members, set
    /// patron limits, library-wide scan and acquire, run the job queue, fix
    /// the catalog, invite branches, approve requests.
    AdminControls {
        #[command(subcommand)]
        /// Administrator switches verb.
        command: AdminControlsCommand,
    },
    /// List, approve or refuse recoveries of patrons who lost their second
    /// factor and recovery codes, or set how long they wait.
    Recovery {
        #[command(subcommand)]
        /// Recovery verb.
        command: RecoveryCommand,
    },
}

#[derive(Debug, Subcommand)]
/// `bookclerk users recovery` verbs.
pub enum RecoveryCommand {
    /// Print the pending recoveries.
    List,
    /// Complete a user's pending recovery now: set the password they
    /// chose and remove their authenticator app, passkeys and recovery
    /// codes. No notice is mailed from the command line.
    Approve {
        /// Login name or user id.
        user: String,
    },
    /// Refuse a user's pending recovery; nothing about the account changes.
    Refuse {
        /// Login name or user id.
        user: String,
    },
    /// Print the delayed self-recovery waits, or change them.
    Policy {
        /// Days a Member's recovery waits before it completes on its own,
        /// 0 to 90; 0 means only an approval completes it.
        #[arg(long, value_name = "DAYS")]
        member_days: Option<u32>,
        /// Days an Administrator's or Owner's recovery waits, 0 to 90.
        #[arg(long, value_name = "DAYS")]
        administrator_days: Option<u32>,
    },
}

#[derive(Debug, Subcommand)]
/// `bookclerk users admin-controls` verbs.
pub enum AdminControlsCommand {
    /// Print an Administrator's switches, or the library's default.
    Get {
        /// Login name or user id.
        #[arg(required_unless_present = "default", conflicts_with = "default")]
        user: Option<String>,
        /// The library's default, which Administrators follow unless a
        /// switch is set for them alone.
        #[arg(long)]
        default: bool,
    },
    /// Change switches of an Administrator, or of the library's default.
    /// Switches not named keep their value.
    Set {
        /// Login name or user id.
        #[arg(required_unless_present = "default", conflicts_with = "default")]
        user: Option<String>,
        /// Change the library's default instead of one Administrator's.
        #[arg(long)]
        default: bool,
        /// Turn a switch on (`manage_members`, `set_patron_limits`,
        /// `library_scan`, `run_jobs`, `fix_catalog`, `invite_branches`,
        /// `approve_requests`). Repeatable.
        #[arg(long, value_name = "SWITCH")]
        allow: Vec<String>,
        /// Turn a switch off. Repeatable.
        #[arg(long, value_name = "SWITCH")]
        deny: Vec<String>,
        /// Make the Administrator follow the library's default for a
        /// switch again. Repeatable; `all` names every switch.
        #[arg(long, value_name = "SWITCH", conflicts_with = "default")]
        follow_default: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
/// `bookclerk users controls` verbs.
pub enum ControlsCommand {
    /// Print a patron's controls, or the library's default.
    Get {
        /// Login name or user id.
        #[arg(required_unless_present = "default", conflicts_with = "default")]
        user: Option<String>,
        /// The library's default, which patrons follow unless a control is
        /// set for them alone.
        #[arg(long)]
        default: bool,
    },
    /// Change controls of a patron, or of the library's default. Controls
    /// not named keep their value.
    Set {
        /// Login name or user id.
        #[arg(required_unless_present = "default", conflicts_with = "default")]
        user: Option<String>,
        /// Change the library's default instead of one patron's controls.
        #[arg(long)]
        default: bool,
        /// Allow a control (`link_accounts`, `download`, `edit_metadata`,
        /// `upload`, `request_books`, `see_prices`). Repeatable.
        #[arg(long, value_name = "CONTROL")]
        allow: Vec<String>,
        /// Turn a control off. Repeatable.
        #[arg(long, value_name = "CONTROL")]
        deny: Vec<String>,
        /// Make the patron follow the library's default for a control
        /// again. Repeatable; `all` names every control.
        #[arg(long, value_name = "CONTROL", conflicts_with = "default")]
        follow_default: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
/// `bookclerk users scope` verbs.
pub enum ScopeCommand {
    /// Print a patron's scope, or the library's default.
    Get {
        /// Login name or user id.
        #[arg(required_unless_present = "default", conflicts_with = "default")]
        user: Option<String>,
        /// The library's default scope, which patrons without their own
        /// follow.
        #[arg(long)]
        default: bool,
    },
    /// Replace a patron's scope, or the library's default. With no
    /// `--include` or `--exclude`, the scope hides nothing.
    Set {
        /// Login name or user id.
        #[arg(required_unless_present = "default", conflicts_with = "default")]
        user: Option<String>,
        /// Set the library's default scope instead of one patron's.
        #[arg(long)]
        default: bool,
        /// Show only books with this value (`genre=Kids`); fields are
        /// genre, series, author, narrator, tag (a library tag) and
        /// collection. Repeatable: a book needs
        /// one.
        #[arg(long, value_name = "FIELD=VALUE")]
        include: Vec<String>,
        /// Hide books with this value, whatever `--include` says.
        /// Repeatable.
        #[arg(long, value_name = "FIELD=VALUE")]
        exclude: Vec<String>,
        /// Hide books a store or metadata file marks as explicit content.
        #[arg(long)]
        hide_explicit: bool,
        /// Drop the patron's own scope so they follow the library's default.
        #[arg(
            long,
            conflicts_with_all = ["default", "include", "exclude", "hide_explicit"]
        )]
        follow_default: bool,
    },
}

/// Runs a `users` command.
///
/// # Errors
///
/// Returns an error for an unknown user, an invalid rule, or a failed read
/// or write.
pub async fn run(
    command: UsersCommand,
    config: &Config,
    format: OutputFormat,
) -> anyhow::Result<()> {
    let plane = crate::registry::open_host(config).await?;
    let store = &plane.store;
    let command = match command {
        UsersCommand::Scope { command } => command,
        UsersCommand::Controls { command } => return run_controls(store, command, format).await,
        UsersCommand::AdminControls { command } => {
            return run_admin_controls(store, command, format).await
        }
        UsersCommand::Recovery { command } => return run_recovery(store, command, format).await,
    };
    match command {
        ScopeCommand::Get { user, default } => match (user, default) {
            (_, true) => print_default(format, &default_patron_scope(store).await?),
            (Some(user), false) => {
                let user = resolve_user(store, &user).await?;
                let assigned = assigned_patron_scope(store, user.id).await?;
                print_user(format, &user, &assigned.scope, assigned.own)
            }
            (None, false) => anyhow::bail!("name a user or pass --default"),
        },
        ScopeCommand::Set {
            user,
            default,
            include,
            exclude,
            hide_explicit,
            follow_default,
        } => {
            let scope = if follow_default {
                None
            } else {
                Some(scope_from_args(&include, &exclude, hide_explicit)?)
            };
            match (user, default) {
                (_, true) => {
                    let actor = ConfigActor::Operator { id: "cli".into() };
                    let stored =
                        set_default_patron_scope(store, &actor, scope.unwrap_or_default()).await?;
                    print_default(format, &stored.body)
                }
                (Some(user), false) => {
                    let user = resolve_user(store, &user).await?;
                    let assigned = set_patron_scope(store, user.id, scope).await?;
                    print_user(format, &user, &assigned.scope, assigned.own)
                }
                (None, false) => anyhow::bail!("name a user or pass --default"),
            }
        }
    }
}

/// Runs a `users controls` command.
///
/// # Errors
///
/// Returns an error for an unknown user or control, or a failed read or
/// write.
async fn run_controls(
    store: &bookclerk_library::LibraryStore,
    command: ControlsCommand,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        ControlsCommand::Get { user, default } => match (user, default) {
            (_, true) => print_default_controls(format, &default_member_controls(store).await?),
            (Some(user), false) => {
                let user = resolve_user(store, &user).await?;
                let assigned = assigned_member_controls(store, &user).await?;
                print_user_controls(format, &user, &assigned)
            }
            (None, false) => anyhow::bail!("name a user or pass --default"),
        },
        ControlsCommand::Set {
            user,
            default,
            allow,
            deny,
            follow_default,
        } => {
            let mut changes = Vec::new();
            for (names, value) in [(&allow, Some(true)), (&deny, Some(false))] {
                for name in names {
                    changes.push((parse_control(name)?, value));
                }
            }
            for name in &follow_default {
                if name.trim() == "all" {
                    changes.extend(
                        MemberControl::ALL
                            .into_iter()
                            .map(|control| (control, None)),
                    );
                } else {
                    changes.push((parse_control(name)?, None));
                }
            }
            if changes.is_empty() {
                anyhow::bail!("name a control with --allow, --deny or --follow-default");
            }
            // Only the named controls change, each against what is stored
            // as the write runs, so a concurrent edit of another control
            // is kept.
            match (user, default) {
                (_, true) => {
                    let mut named = ControlOverrides::default();
                    for (control, value) in changes {
                        named.set(control, Some(value.unwrap_or(true)));
                    }
                    let actor = ConfigActor::Operator { id: "cli".into() };
                    let stored = change_default_member_controls(store, &actor, &named).await?;
                    print_default_controls(format, &stored.body)
                }
                (Some(user), false) => {
                    let user = resolve_user(store, &user).await?;
                    let mut named = ControlChanges::default();
                    for (control, value) in changes {
                        named.set(control, Some(ControlChoice::of(value)));
                    }
                    let (user, assigned) =
                        change_member_control_overrides_for(store, &user, &named).await?;
                    print_user_controls(format, &user, &assigned)
                }
                (None, false) => anyhow::bail!("name a user or pass --default"),
            }
        }
    }
}

/// Parses a control name.
fn parse_control(name: &str) -> anyhow::Result<MemberControl> {
    MemberControl::parse(name.trim()).ok_or_else(|| {
        let known: Vec<&str> = MemberControl::ALL.iter().map(|c| c.as_str()).collect();
        anyhow::anyhow!("unknown control `{name}`; use one of {}", known.join(", "))
    })
}

/// The text form of one control's value.
fn allowed_word(value: bool) -> &'static str {
    if value {
        "allowed"
    } else {
        "off"
    }
}

/// Prints the library's default controls.
fn print_default_controls(format: OutputFormat, controls: &MemberControls) -> anyhow::Result<()> {
    emit(format, &json!({ "controls": controls }), || {
        println!("Default member controls");
        for control in MemberControl::ALL {
            println!(
                "  {:<14} {}",
                control.as_str(),
                allowed_word(controls.allows(control))
            );
        }
    })
}

/// Prints a patron's controls.
fn print_user_controls(
    format: OutputFormat,
    user: &UserRecord,
    assigned: &AssignedControls,
) -> anyhow::Result<()> {
    let applies = role_has_controls(user.role);
    let follows_default = role_follows_default_controls(user.role);
    emit(
        format,
        &json!({
            "user_id": user.id,
            "defaults": assigned.defaults,
            "overrides": assigned.overrides,
            "effective": assigned.effective,
            "applies": applies,
            "follows_default": follows_default,
        }),
        || {
            println!("User {}", user.id);
            if !applies {
                println!(
                    "  not applied: a {} may always do everything",
                    user.role.as_str()
                );
            }
            for control in MemberControl::ALL {
                let source = if assigned.overrides.get(control).is_some() {
                    "set for this user"
                } else if follows_default {
                    "library default"
                } else {
                    "not set"
                };
                println!(
                    "  {:<14} {} ({source})",
                    control.as_str(),
                    allowed_word(assigned.effective.allows(control))
                );
            }
        },
    )
}

/// Runs a `bookclerk users recovery` verb, as the operator.
///
/// # Errors
///
/// Returns an error when the user is unknown, has no pending recovery, the
/// recovery can no longer complete, a wait is out of range, or the library
/// cannot be read or written.
async fn run_recovery(
    store: &bookclerk_library::LibraryStore,
    command: RecoveryCommand,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        RecoveryCommand::List => {
            let mut all = Vec::new();
            let mut after = None;
            loop {
                let page = store.pending_recoveries(after, 200).await?;
                let Some(last) = page.last() else { break };
                after = Some(last.user_id);
                all.extend(page);
            }
            // A recovery whose account changed role since it started waits
            // for an approval: its wait was computed for the old role.
            for r in &mut all {
                let role = store.get_user(r.user_id).await?.map(|user| user.role);
                r.completes_at = role.and_then(|role| r.completes_at_for(role));
            }
            let rows: Vec<_> = all
                .iter()
                .map(|r| {
                    json!({
                        "user_id": r.user_id,
                        "email": r.email,
                        "started_at": r.started_at,
                        "completes_at": r.completes_at,
                    })
                })
                .collect();
            emit(format, &rows, || {
                if all.is_empty() {
                    println!("No recovery is pending.");
                }
                for r in &all {
                    let completes = r.completes_at.map_or_else(
                        || "waits for an approval".to_string(),
                        |at| format!("completes {}", at.to_rfc3339()),
                    );
                    println!(
                        "user {} <{}>: started {}, {completes}",
                        r.user_id,
                        r.email,
                        r.started_at.to_rfc3339()
                    );
                }
            })
        }
        RecoveryCommand::Approve { user } => {
            let user = resolve_user(store, &user).await?;
            let Some(request) = store.recovery_request(user.id).await? else {
                anyhow::bail!("user {} has no pending recovery", user.id);
            };
            let Some(done) = store
                .complete_recovery(
                    user.id,
                    &RecoveryCompletion::Approved {
                        actor: "operator".into(),
                        started_at: request.started_at,
                        role: user.role,
                    },
                    chrono::Utc::now(),
                )
                .await?
            else {
                anyhow::bail!(
                    "the recovery of user {} was not completed: it was cancelled or started \
                     again meanwhile, or the account is disabled, changed role or no longer has \
                     the address it started from; list the recoveries again before acting",
                    user.id
                );
            };
            emit(
                format,
                &json!({ "user_id": user.id, "revoked_sessions": done.revoked_sessions }),
                || println!("Recovered user {}.", user.id),
            )
        }
        RecoveryCommand::Refuse { user } => {
            let user = resolve_user(store, &user).await?;
            let Some(request) = store.recovery_request(user.id).await? else {
                anyhow::bail!("user {} has no pending recovery", user.id);
            };
            match store
                .refuse_recovery(user.id, "operator", request.started_at, user.role)
                .await?
            {
                RecoveryRefusal::Refused => {}
                RecoveryRefusal::NoRecovery => {
                    anyhow::bail!("user {} has no pending recovery", user.id)
                }
                RecoveryRefusal::Changed => anyhow::bail!(
                    "the recovery of user {} started again meanwhile; list it and try again",
                    user.id
                ),
            }
            emit(format, &json!({ "user_id": user.id }), || {
                println!("Refused the recovery of user {}.", user.id);
            })
        }
        RecoveryCommand::Policy {
            member_days,
            administrator_days,
        } => {
            // Only the waits given change, so a change someone else made to
            // the other one meanwhile is kept.
            let policy = store
                .update_recovery_policy(member_days, administrator_days, "operator")
                .await?;
            emit(
                format,
                &json!({
                    "member_delay_days": policy.member_delay_days,
                    "administrator_delay_days": policy.administrator_delay_days,
                }),
                || {
                    println!(
                        "Members wait {} days, Administrators and Owners {} (0 means an \
                         approval is needed).",
                        policy.member_delay_days, policy.administrator_delay_days
                    );
                },
            )
        }
    }
}

/// Runs a `users admin-controls` command. The CLI writes as the operator.
///
/// # Errors
///
/// Returns an error for an unknown user or switch, or a failed read or
/// write.
async fn run_admin_controls(
    store: &bookclerk_library::LibraryStore,
    command: AdminControlsCommand,
    format: OutputFormat,
) -> anyhow::Result<()> {
    match command {
        AdminControlsCommand::Get { user, default } => match (user, default) {
            (_, true) => {
                print_default_admin_controls(format, &default_admin_controls(store).await?)
            }
            (Some(user), false) => {
                let user = resolve_user(store, &user).await?;
                let assigned = assigned_admin_controls(store, &user).await?;
                print_user_admin_controls(format, &user, &assigned)
            }
            (None, false) => anyhow::bail!("name a user or pass --default"),
        },
        AdminControlsCommand::Set {
            user,
            default,
            allow,
            deny,
            follow_default,
        } => {
            let mut changes = Vec::new();
            for (names, value) in [(&allow, Some(true)), (&deny, Some(false))] {
                for name in names {
                    changes.push((parse_admin_control(name)?, value));
                }
            }
            for name in &follow_default {
                if name.trim() == "all" {
                    changes.extend(AdminControl::ALL.into_iter().map(|control| (control, None)));
                } else {
                    changes.push((parse_admin_control(name)?, None));
                }
            }
            if changes.is_empty() {
                anyhow::bail!("name a switch with --allow, --deny or --follow-default");
            }
            // Only the named switches change, read and written in one
            // guarded step, so a concurrent edit of another switch stays.
            match (user, default) {
                (_, true) => {
                    let mut patch = DefaultSwitchChanges::default();
                    for (control, value) in changes {
                        patch.set(control, Some(value.unwrap_or(true)));
                    }
                    let actor = ConfigActor::Operator { id: "cli".into() };
                    let stored = change_default_admin_controls(store, &actor, &patch).await?;
                    print_default_admin_controls(format, &stored.body)
                }
                (Some(user), false) => {
                    let user = resolve_user(store, &user).await?;
                    let mut patch = OverrideSwitchChanges::default();
                    for (control, value) in changes {
                        let choice = match value {
                            Some(true) => AdminSwitchChoice::On,
                            Some(false) => AdminSwitchChoice::Off,
                            None => AdminSwitchChoice::Default,
                        };
                        patch.set(control, Some(choice));
                    }
                    let assigned = change_admin_control_overrides(store, user.id, &patch).await?;
                    print_user_admin_controls(format, &user, &assigned)
                }
                (None, false) => anyhow::bail!("name a user or pass --default"),
            }
        }
    }
}

/// Parses an Administrator switch name.
fn parse_admin_control(name: &str) -> anyhow::Result<AdminControl> {
    AdminControl::parse(name.trim()).ok_or_else(|| {
        let known: Vec<&str> = AdminControl::ALL.iter().map(|c| c.as_str()).collect();
        anyhow::anyhow!("unknown switch `{name}`; use one of {}", known.join(", "))
    })
}

/// Prints the library's default Administrator switches.
fn print_default_admin_controls(
    format: OutputFormat,
    controls: &AdminControls,
) -> anyhow::Result<()> {
    emit(format, &json!({ "controls": controls }), || {
        println!("Default Administrator switches");
        for control in AdminControl::ALL {
            println!(
                "  {:<18} {}",
                control.as_str(),
                allowed_word(controls.allows(control))
            );
        }
    })
}

/// Prints an Administrator's switches.
fn print_user_admin_controls(
    format: OutputFormat,
    user: &UserRecord,
    assigned: &AssignedAdminControls,
) -> anyhow::Result<()> {
    let applies = user.role == UserRole::Administrator;
    emit(
        format,
        &json!({
            "user_id": user.id,
            "defaults": assigned.defaults,
            "overrides": assigned.overrides,
            "effective": assigned.effective,
            "applies": applies,
        }),
        || {
            println!("User {}", user.id);
            if !applies {
                println!(
                    "  not applied: the switches limit Administrators only, not a {}",
                    user.role.as_str()
                );
            }
            for control in AdminControl::ALL {
                let source = if assigned.overrides.get(control).is_some() {
                    "set for this user"
                } else {
                    "library default"
                };
                println!(
                    "  {:<18} {} ({source})",
                    control.as_str(),
                    allowed_word(assigned.effective.allows(control))
                );
            }
        },
    )
}

/// Builds a scope from `--include` and `--exclude` values and
/// `--hide-explicit`.
///
/// # Errors
///
/// Returns an error for a value without `=` or an unknown field.
fn scope_from_args(
    include: &[String],
    exclude: &[String],
    hide_explicit: bool,
) -> anyhow::Result<PatronScope> {
    let mut rules = Vec::new();
    for (values, effect) in [
        (include, RuleEffect::Include),
        (exclude, RuleEffect::Exclude),
    ] {
        for raw in values {
            let Some((field, value)) = raw.split_once('=') else {
                anyhow::bail!("`{raw}` is not FIELD=VALUE");
            };
            rules.push(ScopeRule {
                field: parse_field(field)?,
                value: value.to_string(),
                effect,
            });
        }
    }
    Ok(PatronScope {
        rules,
        explicit: if hide_explicit {
            ExplicitContent::Hide
        } else {
            ExplicitContent::Allow
        },
    })
}

/// Parses a rule field name.
fn parse_field(field: &str) -> anyhow::Result<ScopeField> {
    match field.trim().to_ascii_lowercase().as_str() {
        "genre" => Ok(ScopeField::Genre),
        "series" => Ok(ScopeField::Series),
        "author" => Ok(ScopeField::Author),
        "narrator" => Ok(ScopeField::Narrator),
        "tag" => Ok(ScopeField::Tag),
        "collection" => Ok(ScopeField::Collection),
        other => {
            anyhow::bail!(
                "unknown scope field `{other}`: use genre, series, author, narrator, tag or \
                 collection"
            )
        }
    }
}

/// The text form of one rule (`include genre=Kids`).
fn rule_line(rule: &ScopeRule) -> String {
    let effect = match rule.effect {
        RuleEffect::Include => "include",
        RuleEffect::Exclude => "exclude",
    };
    let field = match rule.field {
        ScopeField::Genre => "genre",
        ScopeField::Series => "series",
        ScopeField::Author => "author",
        ScopeField::Narrator => "narrator",
        ScopeField::Tag => "tag",
        ScopeField::Collection => "collection",
    };
    format!("{effect} {field}={}", rule.value)
}

/// Prints the rules of `scope`, or that it hides nothing.
fn print_rules(scope: &PatronScope) {
    if scope.rules.is_empty() {
        println!("  (no rules: every book is visible)");
    }
    for rule in &scope.rules {
        println!("  {}", rule_line(rule));
    }
    match scope.explicit {
        ExplicitContent::Allow => {}
        ExplicitContent::Hide => println!("  hide explicit books"),
    }
}

/// Prints the library's default scope.
fn print_default(format: OutputFormat, scope: &PatronScope) -> anyhow::Result<()> {
    emit(format, &json!({ "scope": scope }), || {
        println!("Default patron scope");
        print_rules(scope);
    })
}

/// Prints a patron's scope.
fn print_user(
    format: OutputFormat,
    user: &UserRecord,
    scope: &PatronScope,
    own: bool,
) -> anyhow::Result<()> {
    let applies = role_is_scoped(user.role);
    emit(
        format,
        &json!({
            "user_id": user.id,
            "scope": scope,
            "own": own,
            "applies": applies,
        }),
        || {
            let source = if own { "own scope" } else { "library default" };
            println!("User {} ({source})", user.id);
            if !applies {
                println!(
                    "  not applied: a {} always sees the whole library",
                    user.role.as_str()
                );
            }
            print_rules(scope);
        },
    )
}

/// Finds a user by login name or id.
///
/// # Errors
///
/// Returns an error when no user matches, or when `user` is one user's
/// login name and another user's id.
async fn resolve_user(
    store: &bookclerk_library::LibraryStore,
    user: &str,
) -> anyhow::Result<UserRecord> {
    let user = user.trim();
    let by_login = store.get_user_by_login_name(user).await?;
    let by_id = match user.parse::<i64>() {
        Ok(id) => store.get_user(id).await?,
        Err(_) => None,
    };
    match (by_login, by_id) {
        (Some(login), Some(numbered)) if login.id != numbered.id => anyhow::bail!(
            "`{user}` is the login name of user {} and also user id {}; rename one",
            login.id,
            numbered.id
        ),
        (Some(found), _) | (None, Some(found)) => Ok(found),
        (None, None) => anyhow::bail!("no user with login name or id `{user}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_library::control_plane::{admin_control_overrides, member_control_overrides};

    #[test]
    fn admin_switches_parse_by_wire_name() {
        assert_eq!(
            parse_admin_control(" run_jobs ").unwrap(),
            AdminControl::RunJobs
        );
        assert!(parse_admin_control("fly").is_err());
    }

    #[test]
    fn controls_parse_by_wire_name() {
        assert_eq!(
            parse_control(" see_prices ").unwrap(),
            MemberControl::SeePrices
        );
        assert!(parse_control("fly").is_err());
        let mut controls = MemberControls::all(true);
        controls.set(MemberControl::Upload, false);
        assert!(!controls.upload && controls.download);
    }

    /// A `users controls set` with the given changes.
    fn set(
        user: Option<&str>,
        allow: &[&str],
        deny: &[&str],
        follow_default: &[&str],
    ) -> ControlsCommand {
        let owned = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect();
        ControlsCommand::Set {
            default: user.is_none(),
            user: user.map(str::to_string),
            allow: owned(allow),
            deny: owned(deny),
            follow_default: owned(follow_default),
        }
    }

    /// A `users admin-controls set` with the given changes.
    fn admin_set(
        user: Option<&str>,
        allow: &[&str],
        deny: &[&str],
        follow_default: &[&str],
    ) -> AdminControlsCommand {
        let owned = |names: &[&str]| names.iter().map(|n| (*n).to_string()).collect();
        AdminControlsCommand::Set {
            default: user.is_none(),
            user: user.map(str::to_string),
            allow: owned(allow),
            deny: owned(deny),
            follow_default: owned(follow_default),
        }
    }

    #[tokio::test]
    async fn admin_controls_commands_read_and_change_defaults_and_overrides() {
        use bookclerk_library::{LibraryStore, UserRole};
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        let admin = store
            .create_user_with_login(UserRole::Administrator, Some("Ada"), Some("ada"), None)
            .await
            .unwrap();
        store
            .create_user_with_login(UserRole::Member, Some("Kit"), Some("kit"), None)
            .await
            .unwrap();

        for format in [OutputFormat::Text, OutputFormat::Json] {
            let get = AdminControlsCommand::Get {
                user: None,
                default: true,
            };
            run_admin_controls(&store, get, format).await.unwrap();
            for user in ["ada", "kit"] {
                let get = AdminControlsCommand::Get {
                    user: Some(user.into()),
                    default: false,
                };
                run_admin_controls(&store, get, format).await.unwrap();
            }
        }

        // The default turns the job queue off; the Administrator follows it.
        run_admin_controls(
            &store,
            admin_set(None, &[], &["run_jobs"], &[]),
            OutputFormat::Text,
        )
        .await
        .unwrap();
        assert!(!default_admin_controls(&store).await.unwrap().run_jobs);
        let assigned = assigned_admin_controls(&store, &admin).await.unwrap();
        assert!(!assigned.effective.run_jobs);

        // An override allows it for this Administrator alone.
        run_admin_controls(
            &store,
            admin_set(Some("ada"), &["run_jobs"], &["fix_catalog"], &[]),
            OutputFormat::Text,
        )
        .await
        .unwrap();
        let assigned = assigned_admin_controls(&store, &admin).await.unwrap();
        assert!(assigned.effective.run_jobs && !assigned.effective.fix_catalog);

        // `all` drops every override again; one name drops one.
        run_admin_controls(
            &store,
            admin_set(Some("ada"), &[], &[], &["all"]),
            OutputFormat::Json,
        )
        .await
        .unwrap();
        assert!(admin_control_overrides(&store, admin.id)
            .await
            .unwrap()
            .is_empty());
        run_admin_controls(
            &store,
            admin_set(Some("ada"), &[], &[], &["run_jobs"]),
            OutputFormat::Json,
        )
        .await
        .unwrap();

        // Mistakes are refused.
        let err = run_admin_controls(
            &store,
            admin_set(Some("ada"), &[], &[], &[]),
            OutputFormat::Text,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("name a switch"), "{err}");
        let err = run_admin_controls(
            &store,
            admin_set(Some("ada"), &["fly"], &[], &[]),
            OutputFormat::Text,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("unknown switch"), "{err}");
        let unnamed = AdminControlsCommand::Get {
            user: None,
            default: false,
        };
        assert!(run_admin_controls(&store, unnamed, OutputFormat::Text)
            .await
            .is_err());
        let unnamed = AdminControlsCommand::Set {
            user: None,
            default: false,
            allow: vec!["run_jobs".into()],
            deny: Vec::new(),
            follow_default: Vec::new(),
        };
        assert!(run_admin_controls(&store, unnamed, OutputFormat::Text)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn controls_commands_read_and_change_defaults_and_overrides() {
        use bookclerk_library::{LibraryStore, UserRole};
        let store = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        let member = store
            .create_user_with_login(UserRole::Member, Some("Kit"), Some("kit"), None)
            .await
            .unwrap();
        let owner = store
            .create_user_with_login(UserRole::Owner, Some("Ola"), Some("ola"), None)
            .await
            .unwrap();

        for format in [OutputFormat::Text, OutputFormat::Json] {
            run_controls(
                &store,
                ControlsCommand::Get {
                    user: None,
                    default: true,
                },
                format,
            )
            .await
            .unwrap();
            for user in ["kit", "ola"] {
                let get = ControlsCommand::Get {
                    user: Some(user.into()),
                    default: false,
                };
                run_controls(&store, get, format).await.unwrap();
            }
        }

        // The default turns uploads off; the member follows it.
        run_controls(&store, set(None, &[], &["upload"], &[]), OutputFormat::Text)
            .await
            .unwrap();
        assert!(!default_member_controls(&store).await.unwrap().upload);
        let assigned = assigned_member_controls(&store, &member).await.unwrap();
        assert!(!assigned.effective.upload);

        // An override allows it for the member alone, and shows in the text.
        run_controls(
            &store,
            set(Some("kit"), &["upload"], &["see_prices"], &[]),
            OutputFormat::Text,
        )
        .await
        .unwrap();
        let assigned = assigned_member_controls(&store, &member).await.unwrap();
        assert!(assigned.effective.upload && !assigned.effective.see_prices);

        // `all` drops every override again.
        run_controls(
            &store,
            set(Some("kit"), &[], &[], &["all"]),
            OutputFormat::Json,
        )
        .await
        .unwrap();
        let overrides = member_control_overrides(&store, member.id).await.unwrap();
        assert!(MemberControl::ALL
            .iter()
            .all(|c| overrides.get(*c).is_none()));
        run_controls(
            &store,
            set(Some("kit"), &[], &[], &["download"]),
            OutputFormat::Json,
        )
        .await
        .unwrap();
        run_controls(
            &store,
            ControlsCommand::Get {
                user: Some(owner.id.to_string()),
                default: false,
            },
            OutputFormat::Text,
        )
        .await
        .unwrap();

        // Mistakes are refused.
        let err = run_controls(&store, set(Some("kit"), &[], &[], &[]), OutputFormat::Text)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("name a control"), "{err}");
        let err = run_controls(
            &store,
            set(Some("kit"), &["fly"], &[], &[]),
            OutputFormat::Text,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("unknown control"), "{err}");
        assert!(run_controls(
            &store,
            set(Some("nobody"), &["upload"], &[], &[]),
            OutputFormat::Text
        )
        .await
        .is_err());
        let unnamed = ControlsCommand::Get {
            user: None,
            default: false,
        };
        assert!(run_controls(&store, unnamed, OutputFormat::Text)
            .await
            .is_err());
        let unnamed = ControlsCommand::Set {
            user: None,
            default: false,
            allow: vec!["upload".into()],
            deny: Vec::new(),
            follow_default: Vec::new(),
        };
        assert!(run_controls(&store, unnamed, OutputFormat::Text)
            .await
            .is_err());
        assert_eq!(allowed_word(true), "allowed");
        assert_eq!(allowed_word(false), "off");
    }

    #[test]
    fn rules_parse_from_field_value_pairs() {
        let scope =
            scope_from_args(&["genre=Kids".into()], &["Series=Discworld".into()], false).unwrap();
        assert_eq!(scope.rules.len(), 2);
        assert_eq!(rule_line(&scope.rules[0]), "include genre=Kids");
        assert_eq!(rule_line(&scope.rules[1]), "exclude series=Discworld");
        assert!(scope_from_args(&["Kids".into()], &[], false).is_err());
        assert!(scope_from_args(&["shelf=Kids".into()], &[], false).is_err());
    }
}
