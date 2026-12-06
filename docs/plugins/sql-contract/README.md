# SQL contract

This folder holds the SQL that every database adapter must accept. The
host writes one portable dialect, and an adapter lowers it to SQLite,
PostgreSQL or Cloudflare D1; a guest never sees engine-specific SQL.

## Versions

- [SQL contract v1](v1.md): the normative grammar for
  `sqlContractVersion = 1`, its limits, and the conformance vectors.

Version 2 is decided but not yet written up: it raises the minimum limits
to what SQLite and PostgreSQL hold and adds snapshot and transaction
handles (see [BookclerkSQL v2](../../adr/bookclerk-sql-v2.md)).

## Next steps

- [SQL database contract](../../adr/sql-database-contract.md): the
  decision behind host-resolved SQL and adapter-owned lowering.
- [BookclerkSQL v2](../../adr/bookclerk-sql-v2.md): D1's retirement and
  the next contract version.
- [Database](../../server/database.md): the adapters Bookclerk ships.
