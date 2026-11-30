#!/usr/bin/env node
/**
 * `ScanDelta`: full and delta passes, removals, stale tokens and the shared
 * token vectors, against a served database under every testkit profile.
 *
 * Needs the `bookclerk-db-testkit` binary (see test-testkit.mjs).
 */
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(fileURLToPath(import.meta.url));
const dist = join(root, "../dist");
const workspace = join(root, "../../..");

const {
  SCAN_STATE_BINDING,
  ScanDelta,
  parseScanDeltaToken,
  scanBookFingerprint,
  scanDeltaGeneration,
  scanDeltaKey,
  scanDeltaMigrations,
  scanDeltaMigrationsFor,
} = await import(join(dist, "scan-delta.js"));
const { TEST_DATABASE_PROFILES, createTestDatabase } = await import(join(dist, "testkit.js"));
const { PluginError } = await import(join(dist, "errors.js"));

function ensureBinary() {
  if (
    process.env.BOOKCLERK_DB_TESTKIT ||
    spawnSync("bookclerk-db-testkit", ["--help"]).status === 0
  ) {
    return;
  }
  const built = join(
    workspace,
    "target/debug",
    process.platform === "win32" ? "bookclerk-db-testkit.exe" : "bookclerk-db-testkit",
  );
  if (!existsSync(built)) {
    const r = spawnSync(
      "cargo",
      ["build", "-p", "bookclerk-db-testkit", "--bin", "bookclerk-db-testkit"],
      { cwd: workspace, stdio: "inherit" },
    );
    assert.equal(r.status, 0, "cargo build -p bookclerk-db-testkit");
  }
  process.env.BOOKCLERK_DB_TESTKIT = built;
}

const isCursorError = (err) => err instanceof PluginError && err.code === "invalid_cursor";

// --- Shared vectors: the same tokens and keys as Rust and Python ------------
{
  const vectors = JSON.parse(readFileSync(join(root, "fixtures/scan-delta-vectors.json"), "utf8"));
  for (const v of vectors.generations) {
    assert.equal(await scanDeltaGeneration(v.account, v.syncToken), v.generation, v.account);
  }
  for (const v of vectors.keys) {
    assert.equal(await scanDeltaKey(new TextEncoder().encode(v.raw)), v.key, v.raw);
  }
  const generation = vectors.generations[0].generation;
  assert.equal(parseScanDeltaToken(`hd1.${generation}`), generation);
  for (const token of [
    "page:2",
    "hd1.",
    "hd1.xyz",
    "hd2.00000000000000000000000000000000",
    "hd1.0000000000000000000000000000000A",
    "hd1.000000000000000000000000000000000",
  ]) {
    assert.throws(() => parseScanDeltaToken(token), isCursorError, token);
  }
  console.log("ok shared vectors and token shape");
}

// --- Fingerprints and migrations --------------------------------------------
{
  const book = (title) => ({ productId: "1", title, lengthMinutes: 10n });
  assert.notEqual(await scanBookFingerprint(book("A")), await scanBookFingerprint(book("B")));
  assert.equal(await scanBookFingerprint(book("A")), await scanBookFingerprint(book("A")));
  const key = await scanDeltaKey(new TextEncoder().encode("account@example.com"));
  assert.equal(key.length, 16);
  assert.equal(scanDeltaMigrationsFor(SCAN_STATE_BINDING).length, 1);
  assert.deepEqual(scanDeltaMigrationsFor("OTHER"), []);
  console.log("ok fingerprints and migrations");
}

// --- No binding: every pass is a full listing, an old token starts over -----
{
  const params = { accountId: "a1", cursor: "", syncToken: "", pageSize: 0 };
  const delta = await ScanDelta.open(undefined, params);
  const books = [{ productId: "1", title: "One" }];
  assert.deepEqual(await delta.page("", books, true), {
    books,
    removed: [],
    syncToken: "",
    complete: true,
  });
  const generation = await scanDeltaGeneration("a1", "");
  await assert.rejects(
    ScanDelta.open(undefined, { ...params, syncToken: `hd1.${generation}` }),
    isCursorError,
  );
  console.log("ok without the binding");
}

ensureBinary();

/**
 * Runs one whole pass over `pages` and returns every reply.
 *
 * @param {object} db - The scan-state binding.
 * @param {string} accountId - The account.
 * @param {string} syncToken - The token the pass starts from.
 * @param {object[][]} pages - Books per store page.
 * @returns {Promise<object[]>} The reply of every page.
 */
async function pass(db, accountId, syncToken, pages) {
  const replies = [];
  const delta = await ScanDelta.open(db, { accountId, cursor: "", syncToken, pageSize: 0 });
  for (let i = 0; i < pages.length; i++) {
    replies.push(await delta.page(i === 0 ? "" : String(i + 1), pages[i], i === pages.length - 1));
  }
  return replies;
}

const migrations = scanDeltaMigrations();
for (const profile of TEST_DATABASE_PROFILES) {
  const kit = await createTestDatabase({ profile, migrations });
  const db = kit.binding;
  try {
    const one = { productId: "1", title: "One" };
    const two = { productId: "2", title: "Two" };
    const three = { productId: "3", title: "Three" };

    // A full pass sends everything, completes the listing and issues a token.
    const full = await pass(db, "acct", "", [[one, two], [three]]);
    assert.deepEqual(full[0].books, [one, two]);
    assert.equal(full[0].syncToken, "");
    assert.equal(full[1].complete, true);
    assert.match(full[1].syncToken, /^hd1\.[0-9a-f]{32}$/);

    // A delta pass sends only changed titles and names the removed ones.
    const twoRenamed = { ...two, title: "Two, revised" };
    const four = { productId: "4", title: "Four" };
    const delta = await pass(db, "acct", full[1].syncToken, [[one, twoRenamed], [four]]);
    assert.deepEqual(delta[0].books, [twoRenamed]);
    assert.deepEqual(delta[1].books, [four]);
    assert.deepEqual(delta[1].removed, ["3"]);
    assert.equal(delta[1].complete, false);
    assert.match(delta[1].syncToken, /^hd1\.[0-9a-f]{32}$/);

    // A pass keeps only its base: the next pass from the delta's token drops
    // the full pass, so the full pass's token no longer works.
    const again = await pass(db, "acct", delta[1].syncToken, [[one, twoRenamed, four]]);
    assert.deepEqual(again[0].books, []);
    assert.deepEqual(again[0].removed, []);
    await assert.rejects(
      ScanDelta.open(db, {
        accountId: "acct",
        cursor: "",
        syncToken: full[1].syncToken,
        pageSize: 0,
      }),
      isCursorError,
    );

    // An unfinished pass's token is refused.
    const unfinished = await ScanDelta.open(db, {
      accountId: "other",
      cursor: "",
      syncToken: "",
      pageSize: 0,
    });
    await unfinished.page("", [one], false);
    const generation = await scanDeltaGeneration("other", "");
    await assert.rejects(
      ScanDelta.open(db, {
        accountId: "other",
        cursor: "",
        syncToken: `hd1.${generation}`,
        pageSize: 0,
      }),
      isCursorError,
    );

    // A pass another pass of the account replaced cannot finish. (Two
    // passes from the same token share a generation, so the replacing pass
    // starts from another one.)
    const base = await pass(db, "race", "", [[one]]);
    const first = await ScanDelta.open(db, {
      accountId: "race",
      cursor: "",
      syncToken: base[0].syncToken,
      pageSize: 0,
    });
    await first.page("", [one], false);
    await pass(db, "race", "", [[one]]);
    await assert.rejects(first.page("2", [two], true), isCursorError);
  } finally {
    await kit.close();
  }
  console.log("ok", profile, "full and delta passes");
}
