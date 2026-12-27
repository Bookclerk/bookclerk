# ADR: Private CI reports are kept by the diagnostics collector

- **Status:** Accepted (decided with the maintainer on 2026-12-03); upload limits extended by [Diagnostics MCP server](diagnostics-mcp.md) (archives also unpack to at most 32 MiB and hold at most 1,000 files); which reports are kept, for how long, and the daily caps amended by [Sealed report lifetimes](sealed-report-lifetimes.md); since 2026-12-25 the triage job hands its output to a separate `file` job, also as a `fuzz-crashes` report, and that job sends the `fuzz-triage` report and files the drafts, so the job that runs the fuzzers never holds the App key ([where the App key may be used](../contributing/automation.md#where-the-app-key-may-be-used))
- **Date:** 2026-12-03
- **Related:** [Security advisory automation](security-advisory-automation.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md),
  [Fuzz-crash triage](../contributing/fuzzing.md#fuzz-crash-triage),
  [Diagnostics](../server/diagnostics.md)

## Context

Two scheduled workflows produce output that must stay private until a fix
ships:

- the daily fuzzing run (`cflite-batch.yml`) keeps crash inputs, its batch
  log, and the triage job's stacks and minimized reproducers;
- the OSV advisory workflow (`osv-advisories.yml`) writes a verdict report
  for every dependency alert, including the ones it did not file.

Job logs and artifacts of this public repository can be read by anyone. So
far each workflow encrypted its output with a passphrase held in the
`FUZZ_CRASH_BUNDLE_KEY` Actions secret and uploaded it as an artifact.
Maintainers were meant to keep a copy of the passphrase to open it.

That doesn't work in practice:

- An Actions secret can't be read back once it is saved, by anyone or any
  token, so the passphrase lived only where someone had written it down.
  When it was lost, nothing sealed with it could be opened.
- Handing a passphrase to each new maintainer, and changing it when one
  leaves, is manual tracking nobody wants to do. Changing it also strands
  every report sealed with the old one.
- Anyone holding the passphrase can open any report, with no record of who
  did.

The diagnostics collector already runs a dashboard where organization
members sign in with GitHub, and it already keeps private data (diagnostics
reports) in B2 with an access log.

## Decision

### 1. Workflows send private output to the collector

A workflow job packs a report directory into a gzip tar and posts it to the
collector's `POST /ci/sealed/<kind>`. No artifact carries it.

Each kind names the one workflow file allowed to send it and how long it is
kept:

| Kind | Sent by | Kept |
| --- | --- | --- |
| `fuzz-crashes` | `cflite-batch.yml` (batch job) | 7 days |
| `fuzz-triage` | `cflite-batch.yml` (triage job) | 90 days |
| `osv-advisories-report` | `osv-advisories.yml` | 30 days |

A later job of the same workflow run can read a report back with
`GET /ci/sealed/<id>`. The triage job reads the batch job's crashes that way.
No other run, and no other workflow, can.

### 2. Jobs prove who they are with GitHub's identity token

A job with `permissions: id-token: write` asks GitHub for an identity token
whose audience is the collector's origin. The collector checks the token's
RS256 signature against GitHub's published keys, and then its claims:

- the issuer is GitHub Actions, and it isn't expired;
- the repository is the one the collector serves;
- `workflow_ref` names a workflow file of that repository at a branch
  (`refs/heads/…`), never a pull request or tag ref;
- the job doesn't run a reusable workflow under another name (any
  `job_workflow_ref` equals `workflow_ref`);
- the workflow is the one the kind allows.

There is no shared secret to leak, rotate or hand out. A pull request from
a fork can't get a token for this repository's branches. A branch run can
upload, so a workflow change can be tried before it merges, and the
dashboard shows the branch beside each report.

### 3. The collector encrypts reports with a key nobody holds

Each report is encrypted with AES-256-GCM under `SEALED_REPORTS_KEY`, a
Worker secret. The report's ID is bound in as additional data, so a stored
object can't be served under another report's ID. The object goes to B2
under `sealed/<kind>/<id>.bin`. The report ingest never lists that prefix.
D1 keeps an index row with the workflow, branch, commit, run and expiry.

The deploy workflow creates the key with `openssl rand` the first time and
never replaces one that exists. It isn't stored anywhere else. Anyone who
could read B2 alone still couldn't read a report, and no person has to keep
the key.

### 4. Maintainers download reports from the dashboard

The dashboard's **Sealed CI reports** page (`/sealed`) lists unexpired
reports with their run, and `/sealed/<id>` downloads one, decrypted.

Both need a dashboard session, and on every request the collector asks
GitHub for the member's role on the repository. Only `admin` and
`maintain` pass, so a maintainer who steps down loses access at once,
without anyone revoking anything. Every download is written to the
dashboard's access log under the maintainer's name.

Issues and draft advisories link to the triage report's page. The link is
safe in a public issue because only maintainers can open it.

### 5. Expired reports are deleted

The collector's cron removes expired reports, object first and then the
index row, so nothing is left that the index can't find.

## Consequences

- `FUZZ_CRASH_BUNDLE_KEY` is no longer used, and the organization secret
  can be deleted. `OSV_REMEDIATION_BUNDLE_KEY` stays: it only seals data
  passed between jobs of one run, which nobody reads afterwards.
- The jobs that send reports need `id-token: write`. The workflows already
  run only on `main` or by hand, so the permission doesn't widen what a pull
  request can do.
- Fuzz triage depends on the collector being up. If an upload fails, the
  step fails and the run shows it. Issues and drafts then say the report
  wasn't kept, and the next run reproduces the crash again.
- The collector's hostname sits behind Cloudflare, whose browser integrity
  check refuses Python's default `Python-urllib` agent with HTTP 403
  (`error code: 1010`) before the Worker sees the request. The client sends
  its own `User-Agent`, and reports an edge refusal by its error code.
- Losing `SEALED_REPORTS_KEY` (deleting the Worker, say) makes stored
  reports unreadable. All of them expire within 90 days anyway, so the
  deploy creates a fresh key and new runs carry on.
- Two new untrusted-input boundaries, GitHub's identity token and key set
  on the collector, and the collector's answers in the CI client, ship with
  seeded fuzz tests against oracles (ADR decision 6 of
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)).
- Upload count is capped at 50 a day and each report at 32 MiB, well above
  what the workflows send, so a misbehaving workflow can't fill the bucket.
