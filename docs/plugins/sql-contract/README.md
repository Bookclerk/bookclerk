# SQL contract

This folder holds the SQL that every database adapter must accept. The
host writes one portable dialect, and an adapter lowers it to SQLite or
PostgreSQL; a guest never sees engine-specific SQL.

## Versions

- [SQL contract v1](v1.md): the normative grammar for
  `sqlContractVersion = 1`, its limits, and the conformance vectors.
- [SQL contract v2](v2.md): `sqlContractVersion = 2`, which keeps the v1
  grammar, raises the minimum limits to what SQLite and PostgreSQL hold,
  and requires streaming and transaction and snapshot handles. It is the
  contract in force: the host refuses an adapter that advertises less.

Version 2 was decided in [BookclerkSQL v2](../../adr/bookclerk-sql-v2.md).

## Next steps

- [SQL database contract](../../adr/sql-database-contract.md): the
  decision behind host-resolved SQL and adapter-owned lowering.
- [BookclerkSQL v2](../../adr/bookclerk-sql-v2.md): D1's retirement and
  the decisions behind contract v2.
- [Database](../../server/database.md): the adapters Bookclerk ships.
