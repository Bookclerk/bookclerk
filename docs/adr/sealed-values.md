# ADR: A sealed value opens only where it was stored

- **Status:** Accepted
- **Date:** 2026-12-25
- **Related:** [Control plane](control-plane.md),
  [Master key store](master-key-store.md),
  [Plugin host values](plugin-host-values.md)

## Context

The library key (`master.key`) seals store sign-ins, the operator token,
plugin secrets, webhook tokens and the database credential. The sealed
bytes live in the library database, which is trusted less than the key:
PostgreSQL can be another machine, run by someone else, and a jailed
plugin drives either database.

The first format, `sealed-v1`, encrypted the value and nothing more. The
row's identity (which plugin, which account, which name) was not
authenticated. Whoever could write the database could not read a secret,
but could copy its ciphertext onto another row. The host opened it there
and handed it on, for example a store sign-in to a plugin as the plugin's
own secret.

An older format, `json-encrypted`, was still read and had the same gap.

## Decision

### 1. The place is part of the seal

`sealed-v2` is XChaCha20-Poly1305, as before, with associated data that
names the one place the value belongs. Its key is derived from the library
key for sealing alone (HKDF-SHA256), so no other use of the library key
shares it.

| Value | Associated data |
| --- | --- |
| A row of `encrypted_secrets` | The table, `kind`, `provider`, `account_type`, `account_id` and `name` |
| A webhook's URL token | The table, the plugin instance and the webhook's name |
| A patron's own notification address | The table, the destination, the notifier instance and the patron |
| The database credential | A fixed purpose; the sealed payload names the plugin |

Each field carries its length, and an absent field differs from an empty
one, so no two places encode alike. The associated data starts with a
fixed text of its own, so a value sealed for one purpose never opens for
another.

### 2. One format, no migration

Every other format is refused, with an error that names the value and says
to set it again. Reading an older format would keep the gap open: the
format column is as writable as the rest of the row, so an attacker would
only have to mark the copy `sealed-v1`.

No version of Bookclerk has been released, so there is no migration. A
development library made before this change is reset (see
[Libraries sealed by an older build](../server/database.md#libraries-sealed-by-an-older-build)).

### 3. The key check binds too

Before a host records a library's key fingerprint, it opens one sealed row
with its key. It checks any row, whatever its format. A row in an older
format can't confirm the key, so the host refuses to record it.

## Consequences

- Whoever writes the database can still delete a sealed value, or put back
  an older value of the **same** row. The seal has no date. Rotate a
  leaked secret where it was issued, not only in Bookclerk.
- The rest of the row is not protected. Someone who can write the database
  can change a plugin's settings, such as the address it sends its own
  secret to. The database's credentials stay as sensitive as before.
- A row can't be renamed in place: moving a value to another identity
  means opening it and sealing it again.
- A new kind of sealed value adds a purpose of its own to `SealedFor` in
  `bookclerk-secrets`.
