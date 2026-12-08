/**
 * Contract fixture: `DatabaseAdapter` entrypoint whose sessions live in the
 * author isolate between `/invoke` calls (Workers RPC stubs cannot be
 * retained across HTTP requests, so `openSession` hands back an object id
 * the launcher addresses with `X-Bookclerk-Target`).
 *
 * The in-memory engine answers `SELECT 1` with one `int64` row and rejects
 * anything else with a typed `unsupported` error. `executeStreamed` runs
 * through the SDK's batch runner: `SELECT big` streams `BIG_PAGES` pages of
 * `PAGE_ROWS` rows of about 1 KiB each through a cursor, so the frames pass
 * one scalar and leave the isolate while the host reads them.
 */

import {
  AdapterDatabaseSession,
  BookclerkEntrypoint,
  DatabaseAdapterEntrypoint,
  PluginError,
  executeAdapterBatchStreamed,
  executeStreamLimits,
} from "@bookclerk/plugin-sdk/workerd";

let opened = 0;
let closed = 0;
// Streamed reads: pages the cursor handed out, and transactions that ended.
let pagesSent = 0;
let commits = 0;
let rollbacks = 0;

const BIG_PAGES = 40;
const PAGE_ROWS = 100;
const WIDE = "r".repeat(1024);

// One memory transaction: `SELECT big` as a cursor, `SELECT 1` whole.
async function begin() {
  return {
    async run(statement) {
      return selectOne(statement);
    },
    async stream(statement) {
      if (statement.sql.trim().toUpperCase() !== "SELECT BIG") {
        const done = selectOne(statement);
        return {
          columns: done.columns,
          rows: (async function* () {
            yield done.rows;
          })(),
        };
      }
      return {
        columns: [
          { name: "n", dbType: "int64" },
          { name: "body", dbType: "text" },
        ],
        rows: (async function* () {
          for (let page = 0; page < BIG_PAGES; page++) {
            pagesSent += 1;
            yield Array.from({ length: PAGE_ROWS }, (_, i) => ({
              values: [
                { kind: "int64", value: BigInt(page * PAGE_ROWS + i) },
                { kind: "text", value: WIDE },
              ],
            }));
          }
        })(),
      };
    },
    async commit() {
      commits += 1;
    },
    async rollback() {
      rollbacks += 1;
    },
  };
}

function selectOne(statement) {
  if (statement.sql.trim().toUpperCase() !== "SELECT 1") {
    throw PluginError.fromWire("unsupported", `memory engine cannot run ${statement.sql}`);
  }
  return {
    rows: [{ values: [{ kind: "int64", value: 1n }] }],
    columns: [{ name: "1", dbType: "int64" }],
    rowsAffected: 0,
  };
}

class MemorySession extends AdapterDatabaseSession {
  constructor() {
    super();
    this.isClosed = false;
  }

  async capabilities() {
    return {
      sqlContractVersion: 1,
      atomicBatch: true,
      returning: false,
      affectedRows: true,
      schemaMigrations: false,
      cancellation: false,
      timing: false,
      maxBinds: 32,
      maxStatements: 8,
      maxResultRows: 1000,
      maxPayloadBytes: 65536,
      maxResultBytes: 262144,
      maxCellBytes: 65536,
      maxRequestBytes: 262144,
      maxAtomicResultBytes: 262144,
      maxStreamedResultBytes: 64 * 1024 * 1024,
      maxStreamedResultRows: 100000,
    };
  }

  async executeStreamed(request) {
    if (this.isClosed) {
      throw PluginError.fromWire("unavailable", "session closed");
    }
    return executeAdapterBatchStreamed(request, begin, {
      timingSource: "memory",
      limits: executeStreamLimits(await this.capabilities()),
    });
  }

  async execute(request) {
    if (this.isClosed) {
      throw PluginError.fromWire("unavailable", "session closed");
    }
    const statements = (request.statements || []).map((stmt) => {
      if (stmt.sql.trim().toUpperCase() !== "SELECT 1") {
        throw PluginError.fromWire("unsupported", `memory engine cannot run ${stmt.sql}`);
      }
      return {
        rows: [{ values: [{ kind: "int64", value: 1n }] }],
        columns: [{ name: "1", dbType: "int64" }],
        rowsAffected: 0,
      };
    });
    return {
      operationId: request.operationId,
      statements,
      timing: { attemptElapsedUs: 1, dbExecutionUs: 0, dbTimingSource: "none" },
    };
  }

  async close() {
    this.isClosed = true;
    closed += 1;
  }

  async bootstrap() {
    return {
      engine:
        `memory opened=${opened} closed=${closed} ` +
        `pages=${pagesSent} commits=${commits} rollbacks=${rollbacks}`,
    };
  }
}

export class DatabaseAdapter extends DatabaseAdapterEntrypoint {
  async openSession() {
    opened += 1;
    return new MemorySession();
  }
}

export default class DbAdapterPlugin extends BookclerkEntrypoint {
  async describe() {
    return { displayName: "Database adapter contract fixture" };
  }
}
