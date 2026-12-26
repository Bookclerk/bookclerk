# ADR: Responsive on small servers

- **Status:** Accepted
- **Date:** 2026-12-26
- **Related:** [Event delivery model](event-delivery-model.md),
  [AI models](ai-models.md), [Rust embedder](rust-embedder.md)

## Context

Bookclerk runs on desktop PCs, but also on a NAS, a single-core VPS and, for
the hosted demo, a container with a quarter of a core. The core is
asynchronous, which keeps threads from blocking on I/O. It does not decide who
gets the processor. On one core, three things made pages wait for seconds:

- Jobs nobody was waiting for (embedding the library, refreshing Discover)
  competed with requests for the core. Embedding took half of all CPU time.
- A page asked the database the same questions several times. Every statement
  crosses to a confined database plugin, which costs CPU on both sides, so
  page time grew with the number of statements.
- On a host that reports one core, the async runtime had one worker thread. A
  task that computed for a while stopped every request.

Measured with a quarter of a core, more memory did not make pages faster. More
CPU did.

## Decision

1. **Background jobs give way.** On hosts with at most two cores, a job
   nobody waits for pauses between small units of work while requests are
   being answered. The pause is bounded and paid back with the same time at
   full speed, so a job runs at half speed at worst and never starves. The
   host does this in process; it needs no operating system priorities, which
   a container or an unprivileged install may not be allowed to set.
2. **The daemon always has at least two worker threads.** The operating
   system then shares one core between a long computation and a request.
3. **A read is made once.** Within a request that only reads, the caller's
   session and user row are read once. What cannot change under its key (a
   stored taste, by generation) is kept in memory by that key.
4. **Repeated work is paced by its own cost.** The work vector index is
   rebuilt, and the web app reads a panel again after a live update, no more
   often than a multiple of how long that took last time. A fast host notices
   nothing; a slow one is not asked faster than it can answer.
5. **Every plugin process carries one copy of the SDK, minified.**

These apply to every install. None is specific to the hosted demo.

## Consequences

- On a busy small server, Discover, embedding and enrichment take longer to
  finish. Scans and downloads do not wait.
- A request that itself waits for a slow store counts as being answered, so
  background jobs run at half speed meanwhile although the core is idle.
- New background job kinds must say whether they give way
  (`JobKind::is_background()`), and work a job shares with requests must be
  marked, or a request could wait for a job that waits for it.
- Another node's new vectors can reach a slow host's search index up to a
  minute later than before.
- Stack traces from the injected SDK have no line structure. Names are kept.

## Alternatives considered

- **Lower operating system priority for plugin processes.** Every process
  serves both pages and jobs, so there is no process to lower, and a CPU quota
  counts a low priority process's time just the same.
- **More memory for the demo.** It would not help the measured case or anyone
  else's server.
- **Running the database in process on small hosts.** The confinement of
  database plugins is an invariant.
