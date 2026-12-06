import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "../dist");

const {
  MAX_LIST_PAGE,
  MAX_PLUGIN_MIGRATION_OPS,
  MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES,
  MAX_PLUGIN_MIGRATION_TOTAL_OPS,
  MAX_SCALAR_BYTES,
} = await import(join(dist, "abi.js"));
const {
  requirePluginMigrationRegistration,
  requirePluginMigrationApplyFits,
  HOST_MIN_STATEMENTS,
  PLUGIN_MIGRATION_APPLY_OVERHEAD,
} = await import(join(dist, "plugin-migrations.js"));

function mig(id, sql = "x", ops = 1) {
  return {
    id,
    operations: Array.from({ length: ops }, () => ({ schema: sql })),
  };
}

function tooLarge(fn) {
  try {
    fn();
    assert.fail("expected payload_too_large");
  } catch (err) {
    assert.equal(err.code, "payload_too_large");
    return err;
  }
}

requirePluginMigrationRegistration(
  Array.from({ length: MAX_LIST_PAGE }, (_, i) => mig(`m${String(i).padStart(3, "0")}`)),
);

{
  const err = tooLarge(() =>
    requirePluginMigrationRegistration(
      Array.from({ length: MAX_LIST_PAGE + 1 }, (_, i) => mig(`m${String(i).padStart(3, "0")}`)),
    ),
  );
  assert.match(err.message, /maxListPage/);
}

requirePluginMigrationRegistration([mig("ops", "x", MAX_PLUGIN_MIGRATION_OPS)]);

{
  const err = tooLarge(() =>
    requirePluginMigrationRegistration([mig("ops", "x", MAX_PLUGIN_MIGRATION_OPS + 1)]),
  );
  assert.match(err.message, /maxPluginMigrationOps/);
}

{
  const per = Math.floor(MAX_PLUGIN_MIGRATION_OPS / 2);
  const n = MAX_PLUGIN_MIGRATION_TOTAL_OPS / per;
  requirePluginMigrationRegistration(
    Array.from({ length: n }, (_, i) => mig(`t${String(i).padStart(3, "0")}`, "x", per)),
  );
}

{
  const per = Math.floor(MAX_PLUGIN_MIGRATION_OPS / 2);
  const n = MAX_PLUGIN_MIGRATION_TOTAL_OPS / per;
  const migrations = Array.from({ length: n }, (_, i) =>
    mig(`t${String(i).padStart(3, "0")}`, "x", per),
  );
  migrations.push(mig("extra", "x", 1));
  const err = tooLarge(() => requirePluginMigrationRegistration(migrations));
  assert.match(err.message, /maxPluginMigrationTotalOps/);
}

requirePluginMigrationRegistration([mig("", "x".repeat(MAX_SCALAR_BYTES))]);

{
  const err = tooLarge(() =>
    requirePluginMigrationRegistration([mig("sql", "x".repeat(MAX_SCALAR_BYTES + 1))]),
  );
  assert.match(err.message, /maxScalarBytes/);
}

{
  const id = "a";
  const sql = "x".repeat(MAX_PLUGIN_MIGRATION_REGISTRATION_BYTES - id.length);
  requirePluginMigrationRegistration([mig(id, sql)]);
}

{
  const half = Math.floor(MAX_SCALAR_BYTES / 2) + 1;
  const sql = "x".repeat(half);
  const err = tooLarge(() => requirePluginMigrationRegistration([mig("a", sql), mig("b", sql)]));
  assert.match(err.message, /maxPluginMigrationRegistrationBytes/);
}

console.log("plugin migration registration N/N+1 bounds ok");

// The typed form (`{ kind, value }`) is held to the same SQL size cap.
requirePluginMigrationRegistration([
  { id: "", operations: [{ kind: "schema", value: "x".repeat(MAX_SCALAR_BYTES) }] },
]);
{
  const err = tooLarge(() =>
    requirePluginMigrationRegistration([
      { id: "", operations: [{ kind: "data", value: "x".repeat(MAX_SCALAR_BYTES + 1) }] },
    ]),
  );
  assert.match(err.message, /bytes; exceeds max/);
}
console.log("ok typed migration ops");

// Each migration's apply batch (operations + 3 host statements) fits the
// adapter's maxStatements: the host minimum by default.
{
  assert.equal(HOST_MIN_STATEMENTS, 40);
  assert.equal(PLUGIN_MIGRATION_APPLY_OVERHEAD, 3);
  requirePluginMigrationApplyFits([mig("fits", "x", 37)]);
  requirePluginMigrationApplyFits([mig("first-party", "x", 97)], 100);
  requirePluginMigrationApplyFits([mig("uncapped", "x", 1000)], 0);
  let thrown;
  try {
    requirePluginMigrationApplyFits([mig("fits", "x", 1), mig("wide", "x", 38)]);
  } catch (err) {
    thrown = err;
  }
  assert.ok(thrown, "a 41-statement batch is refused");
  assert.equal(thrown.wireCode, "limit_exceeded");
  assert.deepEqual(thrown.limit, { limit: "maxStatements", cap: 40, used: 41 });
  assert.match(thrown.message, /`wide`/);
  assert.match(thrown.message, /at most 37 operations/);
}
console.log("ok migration apply batch fits maxStatements");
