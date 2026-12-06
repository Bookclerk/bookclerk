"""Resource bounds for plugin-owned ``databaseMigrations`` registration.

Semantic BookclerkSQL proof stays on the host. This module only rejects
pathological list / SQL sizes before JSON encoding.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Any

from ._abi import (
    MAX_LIST_PAGE,
    MAX_PLUGIN_MIGRATION_OPS,
    MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES,
    MAX_PLUGIN_MIGRATION_TOTAL_OPS,
    MAX_SCALAR_BYTES,
)

if TYPE_CHECKING:
    from .workerd import PluginError

__all__ = [
    "HOST_MIN_STATEMENTS",
    "PLUGIN_MIGRATION_APPLY_OVERHEAD",
    "require_plugin_migration_apply_fits",
    "require_plugin_migration_registration",
]

PLUGIN_MIGRATION_APPLY_OVERHEAD = 3
"""Statements the host adds around a migration's operations when it applies it.

Two serialization-slot statements before them and the journal insert after.
"""

HOST_MIN_STATEMENTS = 100
"""The ``maxStatements`` every adapter advertises at least (the host minimum)."""


def _too_large(message: str) -> PluginError:
    """Build a typed ``payload_too_large`` plugin error.

    Args:
        message: Operator-facing limit text.

    Returns:
        A ``PluginError`` with ``code="payload_too_large"``.
    """
    from .workerd import PluginError

    return PluginError.from_wire("payload_too_large", message)


def _utf8_len(value: object) -> int:
    """UTF-8 byte length of a string-like value (``None`` is empty)."""
    return len(str(value or "").encode("utf-8"))


def _op_sql(op: Any) -> str:
    """Return the schema or data SQL string from one operation object."""
    if isinstance(op, dict):
        schema = op.get("schema")
        if isinstance(schema, str):
            return schema
        data = op.get("data")
        if isinstance(data, str):
            return data
    return ""


def require_plugin_migration_registration(migrations: Any) -> list[Any]:
    """Reject a registration that exceeds ABI resource limits.

    Args:
        migrations: Ordered ``databaseMigrations`` list.

    Returns:
        The same list when within limits, or ``[]`` when ``migrations`` is not a list.

    Raises:
        PluginError: With ``code="payload_too_large"`` when a limit is exceeded.
    """
    if not isinstance(migrations, list):
        return []
    if len(migrations) > MAX_LIST_PAGE:
        raise _too_large(
            f"plugin migration count {len(migrations)} exceeds maxListPage ({MAX_LIST_PAGE})",
        )
    total = 0
    total_ops = 0
    for migration in migrations:
        ops = migration.get("operations") if isinstance(migration, dict) else None
        if not isinstance(ops, list):
            ops = getattr(migration, "operations", None)
        if not isinstance(ops, list):
            ops = []
        ident = migration.get("id") if isinstance(migration, dict) else getattr(migration, "id", "")
        if len(ops) > MAX_PLUGIN_MIGRATION_OPS:
            raise _too_large(
                f"plugin migration `{ident}` has {len(ops)} operations; "
                f"exceeds maxPluginMigrationOps ({MAX_PLUGIN_MIGRATION_OPS})",
            )
        total_ops += len(ops)
        if total_ops > MAX_PLUGIN_MIGRATION_TOTAL_OPS:
            raise _too_large(
                f"plugin migration registration has {total_ops} operations; exceeds "
                f"maxPluginMigrationTotalOps ({MAX_PLUGIN_MIGRATION_TOTAL_OPS})",
            )
        total += _utf8_len(ident)
        if total > MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES:
            raise _too_large(
                f"plugin migration registration is {total} bytes; exceeds "
                f"maxPluginMigrationRegistrationBytes ({MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES})",
            )
        for op in ops:
            n = _utf8_len(_op_sql(op))
            if n > MAX_SCALAR_BYTES:
                raise _too_large(
                    f"plugin migration `{ident}` SQL is {n} bytes; "
                    f"exceeds maxScalarBytes ({MAX_SCALAR_BYTES})",
                )
            total += n
            if total > MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES:
                raise _too_large(
                    f"plugin migration registration is {total} bytes; exceeds "
                    f"maxPluginMigrationRegistrationBytes ({MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES})",
                )
    return migrations


def require_plugin_migration_apply_fits(
    migrations: Any, max_statements: int = HOST_MIN_STATEMENTS
) -> list[Any]:
    """Reject a migration whose apply batch does not fit ``max_statements``.

    The host applies each pending migration as one atomic batch of its
    operations plus :data:`PLUGIN_MIGRATION_APPLY_OVERHEAD` statements and
    refuses one that does not fit, so a migration may have at most
    ``max_statements - 3`` operations. Checked against the host minimum by
    default, which every adapter accepts.

    Args:
        migrations: Ordered ``databaseMigrations`` list.
        max_statements: The adapter's advertised ``maxStatements`` (``0`` sets
            no cap).

    Returns:
        The same list when every migration fits, or ``[]`` when ``migrations``
        is not a list.

    Raises:
        PluginError: With ``code="limit_exceeded"`` for ``maxStatements``,
            naming the migration to split.
    """
    if not isinstance(migrations, list):
        return []
    if max_statements == 0:
        return migrations
    from .limits import LimitExceeded
    from .workerd import PluginError

    for migration in migrations:
        ops = migration.get("operations") if isinstance(migration, dict) else None
        if not isinstance(ops, list):
            ops = getattr(migration, "operations", None)
        operations = len(ops) if isinstance(ops, list) else 0
        batch = operations + PLUGIN_MIGRATION_APPLY_OVERHEAD
        if batch > max_statements:
            ident = (
                migration.get("id") if isinstance(migration, dict) else getattr(migration, "id", "")
            )
            err = PluginError.limit_exceeded(LimitExceeded("maxStatements", max_statements, batch))
            message = (
                f"{err}; plugin migration `{ident}` applies {operations} operations plus "
                f"{PLUGIN_MIGRATION_APPLY_OVERHEAD} host statements in one batch: split it into "
                f"migrations of at most {max(0, max_statements - PLUGIN_MIGRATION_APPLY_OVERHEAD)} "
                "operations"
            )
            raise PluginError(err.code, message, err.details)
    return migrations
