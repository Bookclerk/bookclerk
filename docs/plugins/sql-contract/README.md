# SQL contract

This folder holds the SQL that every database adapter must accept. The
host writes one portable dialect, and an adapter lowers it to SQLite or
PostgreSQL; a guest never sees engine-specific SQL.

## Versions

- [SQL contract v1](v1.md): the normative grammar for
  `sqlContractVersion = 1`, its limits, and the conformance vectors.
- [SQL contract v2](v2.md): `sqlContractVersion = 2`, which keeps the v1
  grammar, raises the minimum limits to what SQLite and PostgreSQL hold,
  and requires streaming and transaction and snapshot handles. Its raised
  minimums apply now; the rest switches on once its prerequisites land,
  and until then v1 is the contract every adapter implements.

Version 2 is planned in [BookclerkSQL v2](../../adr/bookclerk-sql-v2.md):
it raises the minimum limits to what SQLite and PostgreSQL hold and
requires transaction and snapshot handles. Until it lands, v1 is the
contract every adapter implements.

## Next steps

- [SQL database contract](../../adr/sql-database-contract.md): the
  decision behind host-resolved SQL and adapter-owned lowering.
- [BookclerkSQL v2](../../adr/bookclerk-sql-v2.md): D1's retirement and
  the plan for the next contract version.
- [Database](../../server/database.md): the adapters Bookclerk ships.
