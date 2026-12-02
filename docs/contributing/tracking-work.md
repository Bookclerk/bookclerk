# Tracking work

This page explains how Bookclerk tracks planned and in-flight work: the
organization project board, its statuses and views, and the review teams
that views and review requests use.

Everything here lives on GitHub. Issues and pull requests stay the source
of truth; the board only arranges them.

## The project board

The [Bookclerk project](https://github.com/orgs/Bookclerk/projects/1) is
one organization project for the `Bookclerk/bookclerk` repository. New
issues and pull requests are added to it automatically. Finished work stays
on the project until its release ships: closing a milestone archives that
milestone's closed issues and merged or closed pull requests (see
[Archiving a release](#archiving-a-release)).

The board adds one field of its own, **Status**. Every other column comes
from the issue or pull request itself, so it reads the same on the board
and on the issue page:

- labels, milestone, assignees, reviewers and linked pull requests;
- the issue type (Task, Bug or Feature);
- the organization issue fields **Priority** (Urgent, High, Medium, Low),
  **Effort** (High, Medium, Low), **Start date** and **Target date**.

Labels are the taxonomy and milestones are releases. The board adds no
parallel fields for either. Labels also set Priority (see
[Priority](#priority)).

## Statuses

| Status | Meaning |
| --- | --- |
| Backlog | Filed, not yet planned |
| Ready | Planned and ready to pick up |
| In progress | Someone is working on it, or a pull request is linked |
| In review | The pull request is ready for review |
| Queued | The pull request is in the merge queue |
| Done | Closed or merged |

Built-in project workflows and one repository workflow set them, so the
board does not drift:

| Event | Status | Set by |
| --- | --- | --- |
| An issue is opened or added | Backlog | Built-in workflow |
| An item is reopened | Backlog | Built-in workflow |
| A pull request is linked to an issue | In progress | Built-in workflow |
| A review requests changes | In progress | Built-in workflow |
| A pull request is opened as a draft or converted to draft | In progress | `project-status.yml` |
| A pull request is opened, reopened or marked ready for review | In review | `project-status.yml` |
| A pull request leaves the merge queue without merging | In review | `project-status.yml` |
| A pull request enters the merge queue | Queued | `project-status.yml` |
| An item is closed or a pull request is merged | Done | Built-in workflow |

Ready is set by hand when work is planned.

### How pull requests get their status

The built-in workflows cannot see a draft becoming ready for review or a
pull request entering the merge queue, so a repository workflow sets those
statuses:

1. `project-status-trigger.yml` runs on `pull_request` with no token
   permissions and no secrets. It does nothing but finish.
2. Its completion starts `project-status.yml` on `workflow_run` from the
   default branch. `scripts/project_status.py` finds the open pull requests
   on the run's head commit, reads each one's current state and sets its
   Status: **Queued** when it is in the merge queue, **In progress** when it
   is a draft, **In review** otherwise. It adds the pull request to the
   project first when it isn't there yet.

The status comes from the pull request's state when the job runs, not from
the event, so late or out-of-order runs still settle on the right status.
The trigger also runs on every push: a run looks pull requests up by the
head commit it started for, so after a push that run finds nothing and the
push's own run sets the status. A run reads the pull request again after
writing, and sets **Done** when it closed or merged in between, so a
merge racing the run still ends on Done. It runs on edits too, so a `Closes #123`
added to the description later still fills that issue's Start date. Closed and merged pull requests are left to
the built-in workflows.

> [!NOTE]
> The built-in **Item added to project** workflow sets Backlog on every new
> item. Limit it to issues, so it doesn't race the repository workflow on a
> new pull request.

The workflow writes the project with the automation App's token, which
needs the organization permission **Projects: read and write** (see
[Repository automation](automation.md#automation-app)).

## Priority

An issue's **Priority** comes from its labels, so a labeled issue leaves the
**Triage** view without waiting for a person. `project-status.yml` runs when
an issue is opened, reopened, labeled or unlabeled, and sets the Priority
issue field from these labels:

| Label | Priority |
| --- | --- |
| `security` or `fuzz-crash` | High |
| `bug` together with `diagnostics` | Medium, or higher if another label says so |
| `priority:high` | High |
| `priority:medium` | Medium |
| `priority:low` | Low |

The highest level any label gives wins. An issue none of them covers keeps
the Priority it has, so a level set by hand stays until a label sets
another. **Urgent** is never set by the workflow; set it by hand.

To change an issue's Priority, change its `priority:*` label. Setting the
field by hand works too, but the next label change resets it to the level
the labels give.

The review bot labels new issues a little after they open: a type (`bug`,
`enhancement`, `documentation`, `ci`), `security` when the issue is about
the security surface, and one `priority:*` label. Its rules are the
`issue_enrichment.labeling.labeling_instructions` list in the bot's
configuration file at the repository root. Labels that other automation
owns, such as `review-followup`, `diagnostics` and `fuzz-crash`, are left
to that automation.

## Dates

The workflow also fills in the two date issue fields the **Roadmap** view
draws, when they are empty:

| Field | Set to | When |
| --- | --- | --- |
| Start date | The day it runs | An open issue is first assigned, or an open pull request names it as an issue it closes (`Closes #123`) |
| Target date | The milestone's due date | An open issue is in a milestone that has a due date |

A date already on the issue is never changed, so a date set by hand stays,
and moving an issue to another milestone keeps its Target date. Clear the
field to let the workflow fill it again.

## How the issue fields are written

`project-status.yml` writes Priority and the dates with the workflow's own
token (`issues: write`) through the REST issue field values API; it needs no
App permission for them. `PRIORITY_FIELD_ID`, `START_FIELD_ID` and
`TARGET_FIELD_ID` in the workflow are the organization fields' numeric ids.
Read one from `GET /repos/Bookclerk/bookclerk/issues/<number>/issue-field-values`
on an issue that has that field set (`issue_field_id`).

## Archiving a release

The project keeps finished items so the history of the work stays visible;
the **Board** view hides closed items. When a release ships, close its
milestone:

1. Open the milestone under **Issues → Milestones** in the repository.
2. Select **Close**.

`project-status.yml` then archives the project items of the milestone's
closed issues and closed or merged pull requests. Open items in it stay on
the board. Archived items are not deleted: find them in the project's
**Archived items** list and restore them from there.

Items with no milestone are never archived automatically.

> [!NOTE]
> The project's built-in **Auto-archive items** workflow stays off; its
> filter can't match milestones, so it would archive by age instead.

## Views

| View | Shows |
| --- | --- |
| Board | Open items in columns by Status |
| Roadmap | Items on Start and Target date, grouped by milestone |
| By label | Every item, grouped by label |
| Awaiting review | Open, non-draft pull requests, grouped by requested reviewer |
| Follow-ups not started | Open `review-followup` issues still in Backlog, grouped by Priority |
| Triage | Open issues in Backlog with no Priority yet: those no label classifies |

**Follow-ups not started** is where the issues filed for out-of-scope
review findings (see [`AGENTS.md`](../../AGENTS.md#judge-against-the-declared-scope))
wait, so they are picked up rather than lost.

## Review teams

Views and review requests name teams, never individual people. Request a
review from the team that owns the area a change touches; the **Awaiting
review** view then shows each team its queue.

| Team | Reviews changes to |
| --- | --- |
| `maintainers` | Final review and merge decisions; repository governance files |
| `security-reviewers` | The security surface listed in [`AGENTS.md`](../../AGENTS.md#security-surface), including `.github/workflows/` |
| `plugins` | Plugin crates, the plugin host and ABI, the SDKs, `examples/` and `docs/plugins/` |
| `ci` | CI workflows, `scripts/`, `tools/lint`, `.tool-versions` and `fuzz/` |
| `web` | `ui/` and the Workers in `tools/site`, `tools/demo` and `tools/diagnostics-collector` |
| `docs-reviewers` | `docs/` |
| `visual-reviewers` | Screenshot baselines (see [visual testing](ui/visual-testing.md#baselines)) |

Overlaps are deliberate: a workflow change goes to both `ci` and
`security-reviewers`, and a `plugin.capnp` change to both `plugins` and
`security-reviewers`.

> [!NOTE]
> Review requests to these teams are a convention. The `Protect Main`
> ruleset does not require a team's approval.

## Next steps

- [Continuous integration](ci.md): the checks a pull request runs and
  `CI Gate`.
- [Repository automation](automation.md): the automation App and the
  workflows around CI.
