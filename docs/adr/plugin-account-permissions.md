# ADR: Plugins ask an account's owner before using an outside service

- **Status:** Accepted (decisions made with the maintainer on 2026-12-29)
- **Date:** 2026-12-29
- **Related:** [Plugin capabilities v3](plugin-capabilities-v3.md),
  [Plugin host values](plugin-host-values.md),
  [Control plane](control-plane.md)

## Context

The Audible plugin can get a Widevine device file from a service that
Audible doesn't run. The service is sent a request signed with the
account's sign-in, so the account's owner is asked first. That question
was built into the host: it had its own table, route, card, error reason
and `FetchOptions` fields, all named after one store's DRM. Four shared
`output.*` settings (prefer Widevine, prefer xHE-AAC, the device service,
trim Audible's intro) also meant nothing to any other store.

The decryption itself was already only in the plugin. What was left in the
core tied it to one store, kept its words in builds made to ship without
it, and gave no other plugin a way to ask the same kind of question.

## Decision

1. **One general permission.** A storefront declares
   `[[account_permissions]]` in its manifest: a key, a title and a
   description, in the plugin's words. The host stores the questions and
   answers, shows them and enforces who may answer. It never knows what a
   service is for.
2. **The guest names the service when it needs it.** `fetchTitle` carries
   the grants the owner gave. A guest that needs one it wasn't given sends
   nothing and fails with `account_permission_needed`, the key and the
   service. The operator may choose the service in the plugin's settings,
   so the manifest can't name it.
3. **A service is a plain name.** Letters, digits, spaces and `.-_:[]`,
   never a URL. An operator's address may hold a key, and what the guest
   sends is stored and shown to the owner.
4. **An answer covers one key and one service, and one owner.** Another
   service, or another person linked to the account, is asked again. The
   answer names the question it was given to, so a page left open can't
   allow a service that took its place.
5. **One store's settings belong to its plugin.** The four settings moved
   to the Audible plugin. The matching `FetchOptions` fields were deleted
   and the struct renumbered, rather than retired in place: the plugin
   interface isn't frozen yet, and every plugin is rebuilt with it.
6. **CI keeps it so.** `scripts/check-store-free-hosts.sh` fails when the
   core, the schema, an SDK or the web app names Widevine or its device
   files.

## Consequences

- Any storefront can ask for an outside service without a change to the
  host.
- The host can't check that a guest is honest about the service it names,
  or that it sends nothing before it is allowed. The plugin's network
  grant, which the operator approves, is still what limits where it can
  connect.
- Values of the four old settings are not carried over; an operator sets
  them again on the plugin.
- Plugins built against the earlier interface have to be rebuilt.
- The Libation import still knows the classic names of these settings, and
  writes them to the Audible plugin.
- Log redaction still treats fields named after Widevine keys and device
  files as secret, whichever process logs them.
