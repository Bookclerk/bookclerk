# ADR: One-click unsubscribe turns off one notification type at one address

- **Status:** Accepted; built. How the token's key is derived is superseded
  by [Local operator access](local-operator-access.md).
- **Date:** 2026-12-06
- **Related:** [Notifications](notifications.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md),
  [Master key store](master-key-store.md)

## Context

Patron notifications go to addresses each patron added, by the choices
they saved or by the administrators' defaults (see
[Notifications](notifications.md)). Large mail providers now expect bulk
and automated mail to carry a one-click unsubscribe (RFC 8058): a
`List-Unsubscribe` URL that the mail app's own button posts
`List-Unsubscribe=One-Click` to, with no sign-in, no cookies and no page
to fill in. Without it the mail is more likely to be filed as spam, and a
patron who wants less mail has to find the settings page.

The question was what one click turns off: every notification to the
address, every notification of the type, or one type at one address. A
link also needs a credential that lets anyone holding the mail make that
change and nothing else, works on every shared branch of the library, and
outlives the sending node.

## Decision

1. **Scope.** One click turns off that notification type at that address,
   and nothing else. The patron's other types, their other addresses for
   the same type, and the inbox stay as they were. The patron can turn the
   address back on in their settings.
2. **The write.** One atomic batch through the SQL-v1 contract
   (`LibraryStore::unsubscribe_patron_address`). With no saved choice for
   the type, it saves the defaults minus this address as the patron's
   choice; otherwise it removes the address from the saved choice. It
   stamps the choice's `updated_at`, so a router paging the patron's
   addresses at that moment restarts, and drops the address's pending
   deliveries of that type. It is idempotent.
3. **The token.** A stateless token: a version byte, the issue time, the
   patron id, the destination id (16 UUID bytes) and the routed type id,
   followed by a 128-bit truncated HMAC-SHA256, all as one unpadded
   base64url string. The key is `HMAC-SHA256(DEK,
   "bookclerk-unsubscribe-key-v1")`, so every node holding the library's
   master key opens every token, and nothing is stored per message. The
   token stays valid until the address is removed; it grants no session and
   no read.
4. **The routes.** `GET /unsubscribe/{token}` never writes; it shows a page
   whose button posts back. `POST /unsubscribe/{token}` with the RFC 8058
   body makes the change. They live outside `/api/`, so a mail provider can
   post to the exact URL, need no CSRF check, and answer a bad token, or an
   address that is gone, with the same neutral page. Bad tokens count
   against the client in the sign-in throttle, in a bucket of their own.
5. **The ABI.** `NotificationMessage` gains `unsubscribeUrl` (a new
   ordinal), set by the host only for a patron notification sent to that
   patron's own personal address while an `https` public origin is set
   (RFC 8058 needs HTTPS, so a loopback `http` origin gets none). Notifiers
   decide how to show it; the email notifier puts it in `List-Unsubscribe`
   with `List-Unsubscribe-Post` and in both footers. The URL is a
   credential: plugins and SDKs never log it, and log redaction removes
   any quoted `/unsubscribe/{token}`.
6. **Fuzzing.** The token parser and the one-click body reader are sans-IO
   functions in `bookclerk-library::unsubscribe`, covered by the
   `unsubscribe_token` fuzz target with an independent re-signing oracle
   and an independent line-by-line multipart reader.

## Consequences

- A forwarded email lets its recipient turn that one type off at that one
  address, which the patron can undo. That is the cost of RFC 8058's
  no-sign-in button, and the narrow scope keeps it small.
- Rotating the master key (a new DEK) voids every link already sent; the
  patron still has the settings page.
- A delivery whose send job already started when the click lands may still
  arrive once; only pending deliveries are dropped.
- Providers honour the headers only on DKIM-signed mail, so the email
  notifier relies on the operator's mail server to sign. The host never
  holds a DKIM key.
