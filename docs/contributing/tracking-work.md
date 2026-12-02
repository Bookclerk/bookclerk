# Tracking work

This page explains how Bookclerk tracks planned and in-flight work: the
organization project board, its statuses and views, and the review teams
that views and review requests use.

Everything here lives on GitHub. Issues and pull requests stay the source
of truth; the board only arranges them.

## The project board

The [Bookclerk project](https://github.com/orgs/Bookclerk/projects/1) is
one organization project for the `Bookclerk/bookclerk` repository. New
issues and pull requests are added to it automatically, and closed items
are archived two weeks after they last changed.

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

Built-in project workflows set most of these, so the board does not drift:

| Event | Status |
| --- | --- |
| An issue or pull request is opened or added | Backlog |
| An item is reopened | Backlog |
| A pull request is linked to an issue | In progress |
| A review requests changes | In progress |
| An item is closed or a pull request is merged | Done |

Ready is set by hand when work is planned.

> [!NOTE]
> The built-in workflows cannot see a draft becoming ready for review or a
> pull request entering the merge queue. Until a repository workflow sets
> **In review** and **Queued**, set those two by hand.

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
