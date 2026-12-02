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
parallel fields for either.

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
Closed and merged pull requests are left to the built-in workflows.

> [!NOTE]
> The built-in **Item added to project** workflow sets Backlog on every new
> item. Limit it to issues, so it doesn't race the repository workflow on a
> new pull request.

The workflow writes the project with the automation App's token, which
needs the organization permission **Projects: read and write** (see
[Repository automation](automation.md#automation-app)).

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
| Triage | Backlog items with no Priority yet |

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
