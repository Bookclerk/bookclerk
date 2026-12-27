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

Measured with a quarter of a core, going from 700 MB to 3 GB of memory did not
make pages faster. More CPU did.

## Decision

1. **Background jobs give way.** On hosts with at most two cores, a job
   nobody waits for pauses between small units of work while requests are
   being answered. The pause is bounded and paid back with the same time at
   full speed, so a job runs at half speed at worst and never starves. The
   host does this in process; it needs no operating system priorities, which
   a container or an unprivileged install may not be allowed to set.
2. **The daemon and the desktop app have at least two worker threads.** The operating
   system then shares one core between a long computation and a request.
3. **A read is made once.** Within a request that only reads, the caller's
   session and user row are read once. What cannot change under its key (a
   stored taste, by generation) is kept in memory by that key.
4. **Repeated work is paced by its own cost.** The work vector index is
   rebuilt, and the web app reads a panel again after a live update, no more
   often than a multiple of how long that took last time. A fast host notices
   nothing; a slow one is not asked faster than it can answer.
5. **Every plugin process carries one copy of the SDK, minified.**
6. **A plugin the host already knows is not started at launch.** What a
   plugin answered to `describe` is kept on disk. While its files, the host
   build, its configuration and its grant are unchanged, a later launch
   registers it asleep, and its first call starts it (see
   [decision 14](event-delivery-model.md#decision)).
7. **Events are handled in batches.** The host's own event consumers read,
   lease and acknowledge up to 64 events with a fixed number of statements,
   so a large scan does not keep the database busy for minutes.
8. **The server listens before it works.** The router is built before the
   background services start, the OpenAPI documents are built when somebody
   asks for them, a plugin without OIDC clients is not started to be asked for
   them, and the key derived from the operator's password is derived once per
   start. A library that is already embedded is looked through for changes ten
   minutes after the start, not during it.
9. **A page that opens reads each panel once.** The live socket used to make
   every open page read all its panels a second time, in case something had
   changed before it connected. `GET /api/auth/me` and the socket's first
   frame now say where each topic stands, and the page reads again only what
   moved in between.

These apply to every install. None is specific to the hosted demo.

## Consequences

- Measured on the demo library while it was being embedded, before and after:
  seven page loads in a row took 62 s and 38 s with a quarter of a core (mean
  of two and three runs), 16 s and 16 s with a full core (three and four
  runs). In the full-core runs the test machine could not reach the stores,
  and waiting for them filled the first Discover page and some Wishlist loads;
  the other five pages took 7.3 s and 5.6 s. The slowest requests of a first
  page load on a quarter of a core did not get faster. The whole install used
  about 110 MB less private memory. In a 512 MB container the plugin settings
  timed out at start before (three runs of three); after, the same page loads
  took 41 s. With nothing running in the background, pages gained little:
  36 s and 33 s, one run each.
- Decisions 6 to 9 were measured later on the demo library with a quarter of
  a core and 1 GB, three runs before and three after: the server answered
  16 s after its start before, and 7 to 9 s after; it then used about 95 MB
  of private memory instead of 450 MB, because no storefront was running
  yet. The start and seven page loads together took 57 to 67 s before and 39
  to 41 s after; the first Discover page took 14 to 17 s and 12 to 13 s.
  Handling 64 library events for one consumer took 579 reads and 192 write
  batches before, and at most 10 and 5 after.
- On a busy small server, Discover, embedding and enrichment take longer to
  finish. Scans and downloads do not wait.
- A request that itself waits for a slow store counts as being answered, so
  background jobs run at half speed meanwhile although the core is idle.
- A plugin that broke while the host was stopped, with nothing about it
  changed, is reported healthy until something calls it. The failed start
  then drops what was kept, and the next launch starts it and reports why.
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
