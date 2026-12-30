# ADR: What the Linux jail needs from the kernel

- **Status:** Accepted; partly superseded by
  [`plugin-gpu-access.md`](plugin-gpu-access.md), which lets a native guest
  with a graphics card grant create one kind of Unix socket
- **Date:** 2026-12-25
- **Related:** [`plugin-workers-rpc-workerd.md`](plugin-workers-rpc-workerd.md),
  [`untrusted-input-fuzzing.md`](untrusted-input-fuzzing.md)

## Context

The Linux jail is Landlock plus seccomp, applied by an unprivileged
process. Landlock gained its access rights over several kernel releases,
and three things it could not say were left open:

- **Pathname Unix sockets.** A filter saw `socket(AF_UNIX)` but not which
  path a later `connect` named, and Landlock had no right for it before
  Linux 7.1. A native guest with no network could dial the session D-Bus
  or `docker.sock`.
- **Other ways to a socket.** Seccomp refused a list of address families,
  so any family not on it passed, and io_uring made sockets no filter sees.
- **Older kernels.** `isolation = "required"` accepted any kernel with
  Landlock without saying what that kernel leaves out, such as truncating a
  file outside the allowlist before Linux 6.2.

## Decision

1. **Sockets are an allow-list.** Seccomp refuses every address family the
   policy does not name. A native guest may create none. Only a workerd
   front door (its bridge is a Unix socket) and a guest that is nothing but
   a networked database adapter (its driver dials a Unix socket) may create
   Unix ones, and never datagram ones.
2. **What could go around the filter is refused:** io_uring, the x32
   syscall table, and new namespaces through `clone`. `clone3` answers
   `ENOSYS`, so C libraries fall back to `clone`, whose flags a filter can
   read.
3. **`required` keeps the minimum at Linux 5.13**, the first with Landlock.
   What an older kernel cannot refuse through Landlock is refused through
   seccomp where that is possible (truncation, TCP). The rest is reported by
   `bookclerk plugins doctor` and listed in
   [What each kernel enforces](../internals/guest-jail.md#what-each-kernel-enforces).
   Raising the minimum to 6.12 would stop every plugin, the database
   included, on Debian 12 and on Ubuntu 22.04 and 24.04 as they ship.
   Linux 6.12 or later is recommended.
4. **No network namespace.** The family allow-list already makes "no
   network" a property of what a guest may create, on every kernel. A
   namespace of its own needs an unprivileged user namespace, which Docker's
   default seccomp profile and Ubuntu's AppArmor policy refuse, so it could
   only ever be a best-effort extra on some machines. It would not cover
   pathname sockets either.

## Consequences

- A native plugin on Linux can no longer create a Unix socket, not even
  between its own processes. Connected stream pairs (`socketpair`) still
  work, and so do pipes. macOS keeps its per-guest socket directory.
- A native plugin that combines a networked database adapter with another
  entrypoint gets no Unix sockets, so it has to pass its database driver a
  stream from the SDK instead.
- Before Linux 7.1, a workerd front door whose isolate was escaped, or a
  networked database adapter, can still dial host Unix sockets with a path.
  Before 6.12 they can also dial abstract ones, and any guest can signal
  other processes of Bookclerk's user. Running Bookclerk as its own user
  limits both.
- When a distribution's oldest supported kernel passes 6.12, the minimum
  can move.
