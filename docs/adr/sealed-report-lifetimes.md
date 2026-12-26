# ADR: Sealed CI reports are kept only while they need a maintainer

- **Status:** Accepted (decided with the maintainer on 2026-12-16); amends
  [Sealed CI reports](sealed-ci-reports.md) (which reports are kept, for
  how long, and the upload limits); since 2026-12-26 fuzzing is split over
  shards that each send a crashes and a triage report, so a run has several
  of both, and a triage upload keeps the run's crashes reports listed while
  any shard's crashes were not all tried; the caps of both kinds rose from
  10 to 30 a day, because a run can now send six and three of them
  ([shards](../contributing/fuzzing.md#build-disk-use))
- **Date:** 2026-12-16
- **Related:** [Sealed CI reports](sealed-ci-reports.md),
  [Security advisory automation](security-advisory-automation.md),
  [Fuzz-crash triage](../contributing/fuzzing.md#fuzz-crash-triage),
  [OSV advisories](../contributing/automation.md#osv-advisories)

## Context

Two weeks after sealed CI reports went live, the dashboard's **Sealed CI
reports** page listed about 120 reports, and almost none of them needed
anyone:

- `osv-advisories.yml` sealed a full verdict report after every OSV scan
  of `main`, 12 to 26 a day. Each was nearly the same as the last, and
  each was kept 30 days, so the page filled with copies of one snapshot.
- The 50-a-day upload cap counted every kind together. On a busy merge
  day the OSV reports could use it up, and the fuzzing run's crash upload
  would then be refused, so triage would never run.
- The page listed only the newest 200 rows, so a 90-day fuzz triage
  report would drop off it after about ten days of OSV reports.
- A `fuzz-crashes` report only hands crash inputs from the batch job to
  the triage job, yet it stayed on the page for 7 days next to the triage
  report that replaced it.
- A triage report stayed 90 days after the problem it backed was fixed
  and closed.
- The **Deleted** column showed a month and day with no year, so a 90-day
  report read as deleted before a 7-day one.

Everything about these reports must stay private until a fix ships. A
public job log or issue that says an unfixed advisory affects Bookclerk,
or names the fuzz target a crash came from, points at the weakness. A
failed fuzz oracle was filed as a public issue naming its target and
boundary, and the jobs printed counts of affected advisories and filed
drafts.

## Decision

### 1. An upload says whether a maintainer has to act on it

Each upload may carry an `X-Sealed-Meta` header: a JSON object with a
boolean `actionable`, an optional boolean `retires` and, for fuzz
triage, up to 64 crash `signatures`.
The collector parses it sans-IO (`sealed-meta.ts`) and refuses an upload
whose header doesn't read. An upload without the header is kept, as
before.

A report that isn't actionable is not stored. The collector still counts
it against the daily cap and still retires the reports it replaces
(decision 3), then answers `200 {"kept": false}`.

- **OSV verdicts** are actionable when an advisory affects a shipped
  artifact or still waits on call analysis, a draft is open for an
  advisory that no longer affects anything (or that no open alert on a
  shipped lockfile names any more), an alert names an id OSV doesn't
  know, or the call analysis failed.
- **Fuzz triage** is actionable when any crash reproduced, or when the
  reproduce step failed (its logs are then the point).
- **Fuzz crashes** are always kept, because triage reads them back.

### 2. Public logs say the same thing whatever was found

The upload step prints the same line whether the report was kept, and
never its ID. Its ID and URL, empty when it was not kept, pass to the
filing step in a private file under `$RUNNER_TEMP`, never through a step's
`env:`, which the log shows. The OSV `file` step, and the fuzz `reproduce` and `file`
steps, print fixed lines instead of counts; their counts go to the sealed
logs. Every fuzz finding, a failed test oracle included, is filed as a
private draft advisory. The oracle guards an untrusted-input boundary, so
a public issue would point at it before a fix ships.

What stays visible is that the batch job kept crash files, and whether
the seal and triage steps ran. That is how the workflow decides to spend
a triage build, and it names no target. The OSV workflow likewise shows
whether its web bundle and call-analysis steps ran, which follows from
whether an open alert needs them, and names no advisory.

### 3. Each kind has its own lifetime and cap

| Kind | Kept | Uploads a day |
| --- | --- | --- |
| `fuzz-crashes` | Listed until the triage report of the same run is stored, deleted after 7 days | 10 |
| `fuzz-triage` | While a draft advisory it backs is open, then 14 days, 90 days at most | 10 |
| `osv-advisories-report` | The newest actionable report of a branch, 30 days at most | 100 |

- **Latest only.** Each OSV report is a full snapshot, so a new one, kept
  or not, retires the branch's earlier reports. A branch run keeps its
  own, so a workflow change can still be tried before it merges.
- **Consumed.** A triage upload, kept or not, takes the crashes report
  of its run, which it has already read back, off the lists. The report
  keeps its 7 days and stays readable to its run, so a re-run of a triage
  job whose filing step failed still reads it back. When the reproduce
  step failed, or some crash files had no target binary to try, the
  upload says `retires: false` and both reports stay listed, since the
  crashes report holds the inputs a retry needs.
- **Tracked.** Every 6 hours at most, the cron lists the repository's
  advisories with a read-only token (`repository_advisories: read`),
  matches the `<!-- fuzz-crash-signature: … -->` markers to each triage
  report's signatures, and records the GHSA IDs and states. Once every
  signature is on an advisory and every such advisory is closed or
  published, the report's expiry moves to 14 days after the last of
  them. Each check decides from the kind's cap (upload time plus 90
  days), not the current expiry, so an advisory reopened before the
  report is swept gives it its full term back. A listing cut short by its
  page cap moves nothing.
- **Retired** (latest only) means the expiry is set to now: the report
  leaves the lists at once and the next sweep deletes its objects, as for
  any expired report.
- **Caps** count each kind on its own, kept and unkept uploads alike, in a
  `sealed_uploads` table the sweep empties after a day.

### 4. The page groups reports by kind

`/sealed` shows one panel per kind with its lifetime in a sentence, the
deletion date with its year and the days left, and for fuzz triage the
advisories it backs, linked. It lists up to 500 reports and says so when
there are more. The MCP `list_sealed` tool returns the same advisories.

## Consequences

- The page holds a handful of reports, each of which needs someone. On a
  quiet day it holds none.
- There is no history of OSV verdicts. The drafts themselves, and the
  workflow run of each scan, are the record; the newest report explains
  the current state.
- A triage report can be gone when a closed advisory is reopened more
  than 14 days later. The draft advisory keeps the stack and, up to
  4 KiB, the reproducer, and the next run that reproduces the crash
  seals a new report.
- A regression of a crash whose advisory was closed is not filed again,
  as before for advisories; the old public-issue path that allowed it is
  gone with the issues.
- The collector's App token gains one more narrowed permission,
  `repository_advisories: read`, which the automation App already has for
  the workflows.
- The `X-Sealed-Meta` header and GitHub's advisory listing are new
  untrusted inputs, and ship with seeded fuzz tests against oracles
  (`sealed-meta.fuzz.test.ts`), as are the client's reading of the
  collector's `kept: false` answer (`scripts/tests/test_sealed_report.py`).
