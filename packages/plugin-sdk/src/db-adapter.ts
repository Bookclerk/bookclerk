/**
 * Adapter-side batch runner for isolate database adapters.
 *
 * A guest's `executeAtomic` reaches a database adapter wrapped in a durable
 * replay receipt: the host puts a prior-receipt `SELECT` in front of the
 * guest statements, gates every guest write on the receipt row being absent,
 * and appends a stub `INSERT` that claims the receipt. A batch that only
 * reads carries no receipt hint (`guestLen` `0`) and runs as it is. Expired
 * receipts are removed by host maintenance, never by a batch. The
 * adapter's part is to persist the guest reply on that receipt **before**
 * `COMMIT`, so that a retry with the same `operationId` after a lost reply
 * replays the recorded result instead of re-running the writes.
 *
 * {@link executeAdapterBatch} and {@link executeAdapterBatchStreamed} do that
 * part once for every isolate adapter: they run the wrapped statements on the
 * adapter's transaction, skip the guest work a completed prior receipt
 * already covers, run the finalize `UPDATE` that stores the replay payload,
 * and commit only when the reply can be delivered. The streamed variant
 * streams a read-only batch while it runs and commits any other batch
 * first, checking its frames against the advertised streamed budget so a
 * reply the host would refuse never commits.
 *
 * The receipt logic mirrors `bookclerk_db_exec::guest_receipt` in the host,
 * and the payload is the same JSON envelope the host decodes on replay.
 */

import { MAX_SCALAR_BYTES } from "./abi.js";
import {
  encodeExecuteReply,
  type DbColumn,
  type DbRow,
  type ExecuteReply,
  type StatementResult,
} from "./db-execute.js";
import type { DbValue } from "./db-value.js";
import { decodeExecuteStream, validateCell, type ExecuteStreamLimits } from "./db-stream.js";
import { PluginError } from "./errors.js";
import { settledFailure } from "./fetch-stream.js";
import type { AdapterReceipt, AdapterStatement, ExecuteStreamFrame } from "./generated.js";
import { ExecuteStreamFrameCodec, encodeMessage } from "./generated-wire.js";

/** Prior-receipt `SELECT` statements ahead of the guest statements. */
export const GUEST_RECEIPT_WRAP_PREFIX = 1;

/** Index of the prior-receipt `SELECT` inside a receipt wrap. */
export const GUEST_RECEIPT_PRIOR_INDEX = 0;

/** Receipt stub `INSERT` after the guest statements. */
export const GUEST_RECEIPT_STUB_SUFFIX = 1;

/** Largest replay payload, in UTF-8 bytes, a receipt stores for a write batch. */
export const GUEST_REPLAY_PAYLOAD_MAX_BYTES = 65536;

/**
 * Payload stored for a read-only guest batch instead of its rows: reads are
 * not gated, so they run again on replay and need no recorded result.
 */
export const GUEST_READ_ONLY_REPLAY_PAYLOAD = '{"readOnly":true}';

/** Error text when a receipt committed but the reply it should hold was lost. */
export const GUEST_RECEIPT_RESULT_LOST =
  "guest receipt committed without payload; original response lost";

/**
 * `unavailable` message when a concurrent attempt committed the receipt
 * between this attempt's prior-receipt `SELECT` and its stub `INSERT`.
 */
export const GUEST_RECEIPT_CLAIM_LOST =
  "guest receipt claimed by a concurrent attempt; retry to replay it";

/** Encoded size an encoder aims for per `rows` frame (one wider row may exceed it). */
export const STREAM_FRAME_TARGET_BYTES = 64 * 1024;

/** Receipt status of an in-flight claim. */
const STATUS_CLAIMED = "claimed";

/** Finalize `UPDATE` that stores the replay payload on the claimed receipt. */
const FINALIZE_SQL =
  "UPDATE bookclerk_receipts SET payload = ?, status = 'ok' " +
  "WHERE operation_id = ? AND status IN ('claimed', 'applied')";

/**
 * The parts of an {@link AdapterStatement} an adapter executes.
 *
 * `parameterSets` marks an execute-many statement. The batch runner hands
 * {@link AdapterTransaction.run} one ordinary statement per set unless the
 * transaction offers {@link AdapterTransaction.runMany}, so `run` never sees
 * a statement with sets.
 */
export type AdapterBatchStatement = Pick<
  AdapterStatement,
  "sql" | "parameters" | "kind" | "maxRows" | "resultSelection"
> & { parameterSets?: AdapterStatement["parameterSets"] };

/** The parts of an `AdapterExecuteRequest` the batch runner reads. */
export interface AdapterBatchRequest {
  /** Host-chosen idempotency key, echoed on the reply and keyed on the receipt. */
  operationId: string;
  /** Wrapped statements in execution order (proofs are not read). */
  statements: AdapterBatchStatement[];
  /** Receipt hint; `guestLen` `0` means the batch carries no guest receipt. */
  receipt: AdapterReceipt;
  /**
   * Named transaction locks to take before the first statement
   * (`AdapterExecuteRequest.locks`); absent or empty when none.
   */
  locks?: readonly string[];
  /**
   * Indexes of {@link AdapterBatchRequest.statements} that are skip-locked
   * claims (`AdapterExecuteRequest.skipLockedStatements`).
   */
  skipLockedStatements?: readonly number[];
}

/**
 * One open transaction on the adapter's engine.
 *
 * The runner calls `run` once per statement in order, including the finalize
 * statements it adds (canonical SQL with `?` placeholders, lowered by the
 * adapter like any other statement), then `commit`, or `rollback` when any
 * step failed.
 */
export interface AdapterTransaction {
  /**
   * Runs one statement inside the transaction.
   *
   * @param statement - Canonical statement to lower and execute.
   * @returns The statement's result (rows only when `resultSelection` is `rows`).
   */
  run(statement: AdapterBatchStatement): Promise<StatementResult>;
  /**
   * Runs one skip-locked claim (`AdapterExecuteRequest.skipLockedStatements`);
   * optional. An engine with row locks lets the claim's candidate subquery
   * pass over rows another transaction holds (PostgreSQL `FOR UPDATE SKIP
   * LOCKED` before the subquery's closing parenthesis). Without it the runner
   * calls {@link AdapterTransaction.run}, which is also correct: the claim is
   * one statement either way.
   *
   * @param statement - Canonical claim statement to lower and execute.
   * @returns The statement's result.
   */
  runSkipLocked?(statement: AdapterBatchStatement): Promise<StatementResult>;
  /**
   * Takes named transaction locks, held until the transaction ends; called
   * once, before the first statement, when the request names any. An
   * adapter whose engine lets two transactions write at once implements it
   * (one engine lock per name, taken in a fixed order); an adapter whose
   * transactions already exclude every other writer (one writer, as on
   * SQLite) implements it as a no-op, since its writer lock meets every
   * name. Without it a request that names locks is refused with
   * `unsupported` rather than run unlocked.
   *
   * @param names - The lock names, as the host sent them.
   * @returns Resolves once every lock is held.
   */
  lock?(names: readonly string[]): Promise<void>;
  /**
   * Commits the transaction.
   *
   * @returns Resolves once the batch is durable.
   */
  commit(): Promise<void>;
  /**
   * Rolls the transaction back.
   *
   * @returns Resolves once nothing of the batch remains.
   */
  rollback(): Promise<void>;
  /**
   * Runs one `SELECT` as a cursor, for a read-only `executeStreamed` batch;
   * optional. Without it, {@link AdapterTransaction.run} answers each
   * statement whole and its rows go out once it returns.
   *
   * @param statement - Canonical `SELECT` to lower and execute.
   * @returns The columns, then the rows a page at a time.
   */
  stream?(statement: AdapterBatchStatement): Promise<StreamedStatement>;
  /**
   * Runs one execute-many statement (non-empty `parameterSets`, empty
   * `parameters`) inside the transaction; optional. It must mean exactly
   * what running the statement once per set, in order, means: the result
   * sums `rowsAffected` and concatenates returned rows in set order. Offer
   * it to lower a qualifying `INSERT` to fewer engine statements (and
   * advertise `bulkInsert`). Without it the runner calls
   * {@link AdapterTransaction.run} once per set.
   *
   * @param statement - Canonical execute-many statement.
   * @returns The folded result.
   */
  runMany?(statement: AdapterBatchStatement): Promise<StatementResult>;
}

/** Options shared by the batch runners. */
export interface AdapterBatchOptions {
  /** Observability source on the reply timing (for example `sqlite_txn`). */
  timingSource: string;
}

/** Options of {@link executeAdapterBatchStreamed}. */
export interface AdapterBatchStreamedOptions extends AdapterBatchOptions {
  /**
   * The streamed budget this adapter advertises
   * (`executeStreamLimits(caps)`); the host decodes the reply under it.
   */
  limits: ExecuteStreamLimits;
}

/**
 * Runs one host batch in a transaction and commits it with its replay receipt.
 *
 * @param request - The adapter request (`execute`).
 * @param begin - Opens a transaction on the adapter's engine.
 * @param options - Timing source.
 * @returns The committed reply, wrap statements included (the host unwraps it).
 * @throws Whatever a statement, the finalize or `commit` raised, after the
 *   transaction was rolled back; `PluginError` `unavailable` when a prior
 *   receipt committed without its reply.
 */
export async function executeAdapterBatch(
  request: AdapterBatchRequest,
  begin: () => Promise<AdapterTransaction>,
  options: AdapterBatchOptions,
): Promise<ExecuteReply> {
  return inTransaction(begin, (txn) => runAdapterBatch(request, txn, options));
}

/**
 * Frames an isolate adapter hands back lazily: a function the SDK calls in
 * the request where the host first reads the reply, so the query runs and
 * its rows leave the isolate while the host drains them. It returns the
 * frame bytes as a byte-oriented `ReadableStream`, an async iterable of
 * chunks, or one `Uint8Array`.
 *
 * workerd does not let one request use I/O another request opened, so the
 * function must open its own connection or transaction; anything it captures
 * from the `executeStreamed` call is only read, never awaited on.
 */
export type StreamedFrames = () => StreamedFramesSource | Promise<StreamedFramesSource>;

/** What a {@link StreamedFrames} function returns. */
export type StreamedFramesSource =
  ReadableStream<Uint8Array> | AsyncIterable<Uint8Array> | Uint8Array;

/** One statement's result as a cursor: its columns, then pages of rows. */
export interface StreamedStatement {
  /** Column metadata aligned with each row. */
  columns: DbColumn[];
  /** The rows, a page at a time, in order. */
  rows: AsyncIterable<DbRow[]>;
}

/**
 * True when a batch can stream while it runs: it carries no guest receipt
 * and no transaction locks, and every statement is a `SELECT` returning rows, so there is nothing to
 * commit and no tentative result to hide. Everything else commits first.
 *
 * @param request - The adapter request.
 * @returns Whether {@link executeAdapterBatchStreamed} streams it.
 */
export function streamsIncrementally(request: AdapterBatchRequest): boolean {
  return (
    request.receipt.guestLen === 0 &&
    (request.locks ?? []).length === 0 &&
    request.statements.length > 0 &&
    request.statements.every((s) => s.kind === "select" && s.resultSelection === "rows")
  );
}

/**
 * Runs one host batch for `executeStreamed`.
 *
 * A read-only batch ({@link streamsIncrementally}) runs here first, and
 * answers its frames whole when they fit one scalar. A larger read is
 * rolled back and answered with a {@link StreamedFrames} function instead,
 * which runs it again when the host reads the reply and sends each
 * statement's rows in frames of about {@link STREAM_FRAME_TARGET_BYTES} as
 * they come, through {@link AdapterTransaction.stream} when the adapter
 * offers a cursor. Either way the read ends with an `err` frame once the
 * frames pass `options.limits` (bytes, or rows in one statement), and the
 * streamed run rolls back when the host stops reading.
 *
 * Any other batch commits first: the frames are encoded inside the
 * transaction, decoded under `options.limits` the way the host decodes them,
 * and the reassembled reply's encoded size is held to
 * `options.limits.maxBytes` the way the host validates it (the decoder alone
 * allows framing slack past the budget). Any failure rolls the batch back,
 * so nothing commits that the host would refuse, and no tentative row is
 * ever sent. The SDK sends frames past one scalar as a stream.
 *
 * @param request - The adapter request (`executeStreamed`).
 * @param begin - Opens a transaction on the adapter's engine.
 * @param options - Timing source and the advertised streamed budget.
 * @returns The lazy frames of a read, or every frame of the committed reply.
 * @throws `PluginError` `limit_exceeded` when a write's frames do not fit
 *   the budget, or whatever {@link executeAdapterBatch} throws.
 */
export async function executeAdapterBatchStreamed(
  request: AdapterBatchRequest,
  begin: () => Promise<AdapterTransaction>,
  options: AdapterBatchStreamedOptions,
): Promise<Uint8Array | StreamedFrames> {
  if (streamsIncrementally(request)) {
    const small = await readWithin(readBatchFrames(request, begin, options), MAX_SCALAR_BYTES);
    return small ?? (() => streamReadBatch(request, begin, options));
  }
  return inTransaction(begin, async (txn) => {
    const reply = await runAdapterBatch(request, txn, options);
    const frames = encodeExecuteStream(reply, STREAM_FRAME_TARGET_BYTES);
    decodeExecuteStream(frames, options.limits);
    requireReplyWithinBudget(reply, options.limits);
    return frames;
  });
}

/**
 * Reads generated frames whole while they fit `maxBytes`, so a small read
 * answers inline in the call that asked for it.
 *
 * @param chunks - The frames.
 * @param maxBytes - Most bytes to hold.
 * @returns Every frame, or `undefined` once they pass `maxBytes` (the
 *   generator is closed, which rolls its read back).
 */
async function readWithin(
  chunks: AsyncGenerator<Uint8Array>,
  maxBytes: number,
): Promise<Uint8Array | undefined> {
  const parts: Uint8Array[] = [];
  let total = 0;
  for await (const part of chunks) {
    total += part.byteLength;
    if (total > maxBytes) return undefined;
    parts.push(part);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.byteLength;
  }
  return out;
}

/**
 * The frames of a read-only batch as it runs: `head`, each statement and its
 * rows, then `end`, or an `err` frame where it fails. The transaction opens
 * on the first pull and is rolled back when the reader cancels.
 *
 * @param request - A read-only adapter request.
 * @param begin - Opens a transaction on the adapter's engine.
 * @param options - Timing source and the advertised streamed budget.
 * @returns A byte stream of frames.
 */
function streamReadBatch(
  request: AdapterBatchRequest,
  begin: () => Promise<AdapterTransaction>,
  options: AdapterBatchStreamedOptions,
): ReadableStream<Uint8Array> {
  return framesStream(readBatchFrames(request, begin, options));
}

/**
 * Generates the frames of a read-only batch, ending with `err` instead of
 * throwing so the host gets the typed error after the `200`.
 *
 * @param request - A read-only adapter request.
 * @param begin - Opens a transaction on the adapter's engine.
 * @param options - Timing source and the advertised streamed budget.
 * @yields Encoded frames.
 */
async function* readBatchFrames(
  request: AdapterBatchRequest,
  begin: () => Promise<AdapterTransaction>,
  options: AdapterBatchStreamedOptions,
): AsyncGenerator<Uint8Array> {
  const started = Date.now();
  const { limits } = options;
  let txn: AdapterTransaction | undefined;
  let finished = false;
  let sent = 0;
  // Charges a frame against the reply budget. A rows frame's own header is
  // not part of the reassembled reply the host holds to the budget, so it is
  // left out (`header`); the host still checks the reassembled reply.
  const counted = (part: Uint8Array, header = 0): Uint8Array => {
    sent += Math.max(0, part.byteLength - header);
    if (limits.maxBytes > 0 && sent > limits.maxBytes) {
      throw PluginError.limitExceeded({
        limit: limits.bytesLimit,
        cap: limits.maxBytes,
        used: sent,
      });
    }
    return part;
  };
  try {
    yield counted(
      frame({
        kind: "head",
        value: { operationId: request.operationId, statementCount: request.statements.length },
      }),
    );
    txn = await begin();
    for (const [index, statement] of request.statements.entries()) {
      const result = txn.stream
        ? await txn.stream(statement)
        : await statementCursor(txn.run(statement));
      yield counted(
        frame({ kind: "statement", value: { index, columns: result.columns, rowsAffected: 0 } }),
      );
      let rows = 0;
      for await (const page of result.rows) {
        rows += page.length;
        if (limits.maxRows > 0 && rows > limits.maxRows) {
          throw PluginError.limitExceeded({
            limit: limits.rowsLimit,
            cap: limits.maxRows,
            used: rows,
          });
        }
        for (const row of page) {
          if (row.values.length !== result.columns.length) {
            throw PluginError.fromWire(
              "invalid_params",
              `statement ${index} row has ${row.values.length} cells for ${result.columns.length} columns`,
            );
          }
          row.values.forEach(validateCell);
        }
        for (const part of rowsFrames(page)) yield counted(part, ROWS_FRAME_HEADER_BYTES);
      }
    }
    const elapsed = Math.max(0, Date.now() - started) * 1000;
    const end = frame({
      kind: "end",
      value: {
        attemptElapsedUs: elapsed,
        dbExecutionUs: elapsed,
        dbTimingSource: options.timingSource,
      },
    });
    await txn.commit();
    finished = true;
    yield end;
  } catch (err) {
    yield frame({ kind: "err", value: settledFailure(err) });
  } finally {
    if (txn && !finished) {
      try {
        await txn.rollback();
      } catch {
        // The read changed nothing; the reader already has its answer.
      }
    }
  }
}

/**
 * A finished statement result as a cursor of one page.
 *
 * @param result - The statement's result.
 * @returns Its columns and rows.
 */
async function statementCursor(result: Promise<StatementResult>): Promise<StreamedStatement> {
  const done = await result;
  return {
    columns: done.columns,
    rows: (async function* () {
      yield done.rows;
    })(),
  };
}

/**
 * Encodes one page of rows as `rows` frames of about
 * {@link STREAM_FRAME_TARGET_BYTES} each.
 *
 * @param rows - Rows of the open statement.
 * @returns The frames.
 */
function rowsFrames(rows: DbRow[]): Uint8Array[] {
  const parts: Uint8Array[] = [];
  const push = (part: Uint8Array): void => {
    parts.push(part);
  };
  let start = 0;
  let size = 0;
  rows.forEach((row, i) => {
    const estimate = rowSizeEstimate(row);
    if (size > 0 && size + estimate > STREAM_FRAME_TARGET_BYTES) {
      pushRowsFrames(push, rows.slice(start, i));
      start = i;
      size = 0;
    }
    size += estimate;
  });
  pushRowsFrames(push, rows.slice(start));
  return parts;
}

/**
 * A byte stream over generated chunks: pulled one chunk at a time, and a
 * cancel ends the generator (running its `finally`).
 *
 * @param chunks - The chunks.
 * @returns The byte stream.
 */
export function framesStream(chunks: AsyncIterator<Uint8Array>): ReadableStream<Uint8Array> {
  return new ReadableStream<Uint8Array>({
    type: "bytes",
    async pull(controller) {
      // An empty chunk is skipped: a pull that enqueues nothing is not
      // called again, and the reader would wait forever.
      for (;;) {
        const next = await chunks.next();
        if (next.done) {
          controller.close();
          (controller as ReadableByteStreamController).byobRequest?.respond(0);
          return;
        }
        if (next.value.byteLength > 0) {
          // A copy: enqueuing hands the buffer to the stream.
          controller.enqueue(new Uint8Array(next.value));
          return;
        }
      }
    },
    async cancel() {
      await chunks.return?.(undefined);
    },
  });
}

/**
 * Holds a reply's encoded `ExecuteReply` size to the streamed budget, as the
 * host does after it reassembles the frames.
 *
 * Each statement result encodes smaller than the whole reply, so this also
 * covers the host's per-statement byte check under the same budget.
 *
 * @param reply - The reply about to commit.
 * @param limits - The advertised streamed budget (`maxBytes` `0` = unlimited,
 *   as the host reads it).
 * @throws `PluginError` `limit_exceeded` naming `limits.bytesLimit` when the
 *   encoded reply is larger than `limits.maxBytes`.
 */
function requireReplyWithinBudget(reply: ExecuteReply, limits: ExecuteStreamLimits): void {
  if (limits.maxBytes === 0) {
    return;
  }
  const used = encodeExecuteReply(reply).length;
  if (used > limits.maxBytes) {
    throw PluginError.limitExceeded({ limit: limits.bytesLimit, cap: limits.maxBytes, used });
  }
}

/**
 * Opens a transaction, runs `body` in it, commits on success and rolls back
 * on any failure.
 *
 * @param begin - Opens the transaction.
 * @param body - Work to run before `COMMIT`.
 * @returns What `body` returned.
 * @throws What `body` or `commit` threw (a failing rollback does not replace it).
 */
async function inTransaction<T>(
  begin: () => Promise<AdapterTransaction>,
  body: (txn: AdapterTransaction) => Promise<T>,
): Promise<T> {
  const txn = await begin();
  let result: T;
  try {
    result = await body(txn);
    await txn.commit();
  } catch (err) {
    try {
      await txn.rollback();
    } catch {
      // The original failure is the one the host needs to see.
    }
    throw err;
  }
  return result;
}

/**
 * Runs the wrapped statements and the receipt finalize on an open
 * transaction, without committing.
 *
 * The request's transaction locks are taken first, through
 * {@link AdapterTransaction.lock} (a request with locks is refused with
 * `unsupported` when the adapter does not offer it), and each
 * skip-locked claim runs through {@link AdapterTransaction.runSkipLocked}
 * when the adapter offers it.
 *
 * After the prior-receipt `SELECT`, a completed receipt for this operation
 * skips the remaining guest work (its results are padded so the wrap shape
 * stays intact) and the host replays the stored reply.
 *
 * @param request - The adapter request.
 * @param txn - The open transaction.
 * @param options - Timing source.
 * @returns The reply to deliver once the transaction commits.
 * @throws `PluginError` `unavailable` when a prior receipt committed without
 *   its reply, `internal` when the wrap shape is malformed or the payload is
 *   over {@link GUEST_REPLAY_PAYLOAD_MAX_BYTES}, `invalid_params` when a
 *   result cell is not a valid `DbValue`, or whatever `run` threw.
 */
export async function runAdapterBatch(
  request: AdapterBatchRequest,
  txn: Pick<AdapterTransaction, "run" | "runMany" | "lock" | "runSkipLocked">,
  options: AdapterBatchOptions,
): Promise<ExecuteReply> {
  const started = Date.now();
  const total = request.statements.length;
  const guestLen = request.receipt.guestLen;
  const guestHash = request.receipt.guestHash;
  const statements: StatementResult[] = [];
  const locks = request.locks ?? [];
  if (locks.length > 0) {
    if (txn.lock === undefined) {
      throw PluginError.fromWire(
        "unsupported",
        "this adapter takes no transaction locks (AdapterTransaction.lock)",
      );
    }
    await txn.lock(locks);
  }
  const skipLocked = new Set(request.skipLockedStatements ?? []);
  for (const [index, statement] of request.statements.entries()) {
    const runClaim = skipLocked.has(index) ? txn.runSkipLocked : undefined;
    statements.push(
      await (runClaim !== undefined ? runClaim.call(txn, statement) : runStatement(txn, statement)),
    );
    if (guestLen > 0 && shouldSkipRemainingGuestWork(statements, total, guestHash)) {
      while (statements.length < total) {
        statements.push(affected(0));
      }
      break;
    }
  }
  const timing = (): ExecuteReply["timing"] => {
    const elapsed = Math.max(0, Date.now() - started) * 1000;
    return {
      attemptElapsedUs: elapsed,
      dbExecutionUs: elapsed,
      dbTimingSource: options.timingSource,
    };
  };
  // The host refuses a non-finite float64 or TEXT with U+0000; refuse it
  // here, before COMMIT, so the write and its receipt roll back.
  for (const result of statements) {
    for (const row of result.rows) {
      row.values.forEach(validateCell);
    }
  }
  if (guestLen > 0) {
    // No prior receipt, yet the stub claimed nothing: another attempt
    // committed this operation's receipt after the prior-receipt SELECT, and
    // the gated writes saw it. Roll back so the host's retry replays it.
    const prior = statements[GUEST_RECEIPT_PRIOR_INDEX];
    const stub = statements[statements.length - 1];
    if (prior !== undefined && prior.rows.length === 0 && stub?.rowsAffected === 0) {
      throw PluginError.fromWire("unavailable", GUEST_RECEIPT_CLAIM_LOST);
    }
    // A replay answers with the recorded timing, so record what ran.
    const partial: ExecuteReply = {
      operationId: request.operationId,
      statements,
      timing: timing(),
    };
    const readOnly = guestBatchIsReadOnly(request.statements, guestLen);
    for (const statement of guestReceiptFinalizeStatements(
      partial,
      guestLen,
      guestHash,
      readOnly,
    )) {
      await txn.run(statement);
    }
  }
  return { operationId: request.operationId, statements, timing: timing() };
}

/**
 * Runs one statement, an execute-many one included: through
 * {@link AdapterTransaction.runMany} when the transaction offers it,
 * otherwise once per set with the results folded the way the contract
 * defines (summed `rowsAffected`, rows concatenated in set order). A
 * statement's `maxRows` bounds the rows of all its sets together, so an
 * execute-many result past it fails inside the transaction, which the
 * batch runner then rolls back.
 *
 * @param txn - The open transaction.
 * @param statement - The statement to run.
 * @returns The statement's result.
 * @throws `PluginError` `limit_exceeded` (`maxResultRows`) when an
 *   execute-many statement returns more rows than its `maxRows`.
 */
export async function runStatement(
  txn: Pick<AdapterTransaction, "run" | "runMany">,
  statement: AdapterBatchStatement,
): Promise<StatementResult> {
  const sets = statement.parameterSets ?? [];
  if (sets.length === 0) {
    return txn.run(statement);
  }
  const checkRows = (rows: number): void => {
    if (statement.maxRows > 0 && rows > statement.maxRows) {
      throw PluginError.limitExceeded({
        limit: "maxResultRows",
        cap: statement.maxRows,
        used: rows,
      });
    }
  };
  if (txn.runMany !== undefined) {
    const result = await txn.runMany(statement);
    checkRows(result.rows.length);
    return result;
  }
  const folded: StatementResult = { rows: [], columns: [], rowsAffected: 0 };
  for (const set of sets) {
    const result = await txn.run({ ...statement, parameters: set.values, parameterSets: [] });
    folded.rowsAffected += result.rowsAffected;
    if (folded.columns.length === 0) {
      folded.columns = result.columns;
    }
    folded.rows.push(...result.rows);
    checkRows(folded.rows.length);
  }
  return folded;
}

/**
 * True when every guest statement inside the receipt wrap is a `SELECT`.
 *
 * An empty or out-of-range guest slice is not read-only, so a write batch
 * never skips its replay payload.
 *
 * @param statements - The wrapped statements.
 * @param guestLen - Guest statement count from the receipt hint.
 * @returns Whether the batch only reads.
 */
export function guestBatchIsReadOnly(
  statements: readonly Pick<AdapterBatchStatement, "kind">[],
  guestLen: number,
): boolean {
  const end = GUEST_RECEIPT_WRAP_PREFIX + guestLen;
  if (guestLen === 0 || end > statements.length) {
    return false;
  }
  return statements.slice(GUEST_RECEIPT_WRAP_PREFIX, end).every((s) => s.kind === "select");
}

/**
 * Statements that persist the guest reply on the claimed receipt.
 *
 * Empty when the prior receipt already holds a payload, belongs to a
 * different request (the host reports the conflict), or is an in-flight
 * claim whose stub this attempt did not insert.
 *
 * @param partial - The wrapped reply so far (prefix, guest and stub results).
 * @param guestLen - Guest statement count from the receipt hint.
 * @param guestHash - Guest `requestHash` from the receipt hint.
 * @param readOnly - Whether the guest slice only reads ({@link guestBatchIsReadOnly}).
 * @returns The finalize statements to run before `COMMIT`.
 * @throws `PluginError` `unavailable` when a prior receipt committed without
 *   its reply, `internal` when the wrap shape is malformed or the payload is
 *   over {@link GUEST_REPLAY_PAYLOAD_MAX_BYTES}.
 */
export function guestReceiptFinalizeStatements(
  partial: ExecuteReply,
  guestLen: number,
  guestHash: string,
  readOnly: boolean,
): AdapterBatchStatement[] {
  const expected = GUEST_RECEIPT_WRAP_PREFIX + guestLen + GUEST_RECEIPT_STUB_SUFFIX;
  if (partial.statements.length !== expected) {
    throw PluginError.fromWire(
      "internal",
      `guest atomic receipt wrap returned ${partial.statements.length} statements; expected ${expected}`,
    );
  }
  const prior = partial.statements[GUEST_RECEIPT_PRIOR_INDEX];
  const priorHash = prior ? receiptHash(prior) : undefined;
  if (prior && priorHash !== undefined) {
    if (priorHash !== guestHash) {
      return [];
    }
    if (receiptText(prior, "payload", 3) !== undefined) {
      return [];
    }
    const claimed = receiptText(prior, "status", 2) === STATUS_CLAIMED;
    const stubAffected = partial.statements[partial.statements.length - 1]?.rowsAffected ?? 0;
    if (!claimed && stubAffected === 0) {
      throw PluginError.fromWire("unavailable", GUEST_RECEIPT_RESULT_LOST);
    }
    if (claimed && stubAffected === 0) {
      return [];
    }
  }
  const payload = readOnly
    ? GUEST_READ_ONLY_REPLAY_PAYLOAD
    : guestReplayPayload({
        operationId: partial.operationId,
        statements: partial.statements.slice(
          GUEST_RECEIPT_WRAP_PREFIX,
          GUEST_RECEIPT_WRAP_PREFIX + guestLen,
        ),
        timing: partial.timing,
      });
  return [
    {
      sql: FINALIZE_SQL,
      parameters: [
        { kind: "text", value: payload },
        { kind: "text", value: partial.operationId },
      ],
      kind: "execute",
      maxRows: 0,
      resultSelection: "affectedRows",
    },
  ];
}

/**
 * True when the prefix results show a completed prior receipt, so the guest
 * statements must not run again.
 *
 * An in-flight claim with the same hash and a read-only receipt with the
 * same hash do not skip; a receipt with a different hash does (the host
 * reports the conflict).
 *
 * @param results - Results so far.
 * @param total - Wrapped statement count.
 * @param guestHash - Guest `requestHash` from the receipt hint.
 * @returns Whether to pad the remaining results instead of running them.
 */
export function shouldSkipRemainingGuestWork(
  results: readonly StatementResult[],
  total: number,
  guestHash: string,
): boolean {
  if (results.length !== GUEST_RECEIPT_WRAP_PREFIX || total <= GUEST_RECEIPT_WRAP_PREFIX) {
    return false;
  }
  const prior = results[GUEST_RECEIPT_PRIOR_INDEX];
  const priorHash = prior ? receiptHash(prior) : undefined;
  if (!prior || priorHash === undefined) {
    return false;
  }
  const sameHash = priorHash === guestHash;
  const resumesClaim = sameHash && receiptText(prior, "status", 2) === STATUS_CLAIMED;
  const readOnlyReplay =
    sameHash && receiptText(prior, "payload", 3) === GUEST_READ_ONLY_REPLAY_PAYLOAD;
  return !resumesClaim && !readOnlyReplay;
}

/**
 * The replay payload for a guest reply: the JSON envelope the host decodes,
 * `{"operation_id", "statements", "timing"}` with each value in the host's
 * serde form.
 *
 * @param reply - The guest slice of the reply.
 * @returns The payload text.
 * @throws `PluginError` `internal` when a cell does not encode or the
 *   payload is over {@link GUEST_REPLAY_PAYLOAD_MAX_BYTES}.
 */
export function guestReplayPayload(reply: ExecuteReply): string {
  const statements = reply.statements.map(statementJson).join(",");
  const t = reply.timing;
  const text =
    `{"operation_id":${JSON.stringify(reply.operationId)},"statements":[${statements}],` +
    `"timing":{"attemptElapsedUs":${uint(t.attemptElapsedUs)},` +
    `"dbExecutionUs":${uint(t.dbExecutionUs)},` +
    `"dbTimingSource":${JSON.stringify(t.dbTimingSource)}}}`;
  const bytes = new TextEncoder().encode(text).byteLength;
  if (bytes > GUEST_REPLAY_PAYLOAD_MAX_BYTES) {
    throw PluginError.fromWire(
      "internal",
      `guest replay payload is ${bytes} bytes; max is ${GUEST_REPLAY_PAYLOAD_MAX_BYTES}`,
    );
  }
  return text;
}

/**
 * Frames `reply` as the byte sequence `executeStreamed` answers: `head`,
 * each statement with its rows split near `frameTargetBytes`, then `end`. A
 * slice whose frame still exceeds one scalar is halved until each frame fits
 * or holds one row.
 *
 * @param reply - The committed reply.
 * @param frameTargetBytes - Estimated encoded size to aim for per `rows` frame.
 * @param maxBytes - Stop as soon as the frames pass this many bytes.
 * @returns Every frame, concatenated.
 * @throws `PluginError` `limit_exceeded` (`maxScalarBytes`) when the frames
 *   pass `maxBytes`.
 */
export function encodeExecuteStream(
  reply: ExecuteReply,
  frameTargetBytes: number = STREAM_FRAME_TARGET_BYTES,
  maxBytes: number = Number.POSITIVE_INFINITY,
): Uint8Array {
  const parts: Uint8Array[] = [];
  let total = 0;
  const push = (part: Uint8Array): void => {
    total += part.byteLength;
    if (total > maxBytes) {
      throw PluginError.limitExceeded({ limit: "maxScalarBytes", cap: maxBytes, used: total });
    }
    parts.push(part);
  };
  push(
    frame({
      kind: "head",
      value: { operationId: reply.operationId, statementCount: reply.statements.length },
    }),
  );
  reply.statements.forEach((stmt, index) => {
    push(
      frame({
        kind: "statement",
        value: { index, columns: stmt.columns, rowsAffected: stmt.rowsAffected },
      }),
    );
    let start = 0;
    let size = 0;
    stmt.rows.forEach((row, i) => {
      const estimate = rowSizeEstimate(row);
      if (size > 0 && size + estimate > frameTargetBytes) {
        pushRowsFrames(push, stmt.rows.slice(start, i));
        start = i;
        size = 0;
      }
      size += estimate;
    });
    pushRowsFrames(push, stmt.rows.slice(start));
  });
  push(frame({ kind: "end", value: reply.timing }));
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.byteLength;
  }
  return out;
}

/**
 * Encodes `rows` as one or more `rows` frames, halving a slice whose frame
 * exceeds one scalar until each fits or holds one row.
 *
 * @param push - Appends one frame.
 * @param rows - Rows of the open statement.
 */
function pushRowsFrames(push: (part: Uint8Array) => void, rows: DbRow[]): void {
  if (rows.length === 0) {
    return;
  }
  const encoded = frame({ kind: "rows", value: rows });
  if (encoded.byteLength > MAX_SCALAR_BYTES && rows.length > 1) {
    const mid = Math.floor(rows.length / 2);
    pushRowsFrames(push, rows.slice(0, mid));
    pushRowsFrames(push, rows.slice(mid));
    return;
  }
  push(encoded);
}

/**
 * One encoded `ExecuteStreamFrame` message.
 *
 * @param value - The frame.
 * @returns Its single-segment Cap'n Proto bytes.
 */
function frame(value: ExecuteStreamFrame): Uint8Array {
  return encodeMessage(ExecuteStreamFrameCodec, value);
}

/**
 * Bytes a rows frame adds around its rows: the size of an empty one. Its
 * pointers and tag are fixed width, so any rows frame carries this much
 * header beyond what its rows add to the reassembled reply.
 */
const ROWS_FRAME_HEADER_BYTES = frame({ kind: "rows", value: [] }).byteLength;

/**
 * Rough wire size of one row: cell payloads plus pointer and tag words.
 *
 * @param row - The row.
 * @returns Estimated bytes.
 */
function rowSizeEstimate(row: DbRow): number {
  let size = 16;
  for (const value of row.values) {
    if (value.kind === "text") {
      size += new TextEncoder().encode(value.value).byteLength + 24;
    } else if (value.kind === "bytes") {
      size += value.value.byteLength + 24;
    } else {
      size += 24;
    }
  }
  return size;
}

/**
 * The `request_hash` of a prior-receipt row; empty text still counts as a
 * receipt, as it does in the host.
 *
 * @param prior - The prior-receipt `SELECT` result.
 * @returns The hash, or `undefined` when there is no row or the cell is not text.
 */
function receiptHash(prior: StatementResult): string | undefined {
  const cell = receiptCell(prior, "request_hash", 1);
  return cell?.kind === "text" ? cell.value : undefined;
}

/**
 * A text cell of a prior-receipt row, found by column name or, when no
 * column has that name, by position.
 *
 * @param prior - The prior-receipt `SELECT` result.
 * @param column - Column name (`request_hash`, `status`, `payload`).
 * @param fallback - Position used when no column has that name.
 * @returns The non-empty text, or `undefined` when there is no row or the
 *   cell is not non-empty text.
 */
function receiptText(prior: StatementResult, column: string, fallback: number): string | undefined {
  const cell = receiptCell(prior, column, fallback);
  return cell?.kind === "text" && cell.value !== "" ? cell.value : undefined;
}

/**
 * One cell of a prior-receipt row, by column name or else by position.
 *
 * @param prior - The prior-receipt `SELECT` result.
 * @param column - Column name.
 * @param fallback - Position used when no column has that name.
 * @returns The cell, or `undefined` when there is no row or no such cell.
 */
function receiptCell(
  prior: StatementResult,
  column: string,
  fallback: number,
): DbValue | undefined {
  const row = prior.rows[0];
  if (!row) {
    return undefined;
  }
  const named = prior.columns.findIndex((c) => c.name.toLowerCase() === column);
  return row.values[named >= 0 ? named : fallback];
}

/**
 * A result that changed `n` rows and returned none.
 *
 * @param n - Rows affected.
 * @returns The result.
 */
function affected(n: number): StatementResult {
  return { rows: [], columns: [], rowsAffected: n };
}

/**
 * One statement result in serde form.
 *
 * @param stmt - The result.
 * @returns Its JSON text.
 */
function statementJson(stmt: StatementResult): string {
  const rows = stmt.rows.map((row) => `{"values":[${row.values.map(valueJson).join(",")}]}`);
  const columns = stmt.columns.map(columnJson);
  return `{"rows":[${rows.join(",")}],"columns":[${columns.join(",")}],"rowsAffected":${uint(stmt.rowsAffected)}}`;
}

/**
 * One column descriptor in serde form.
 *
 * @param column - The column.
 * @returns Its JSON text.
 */
function columnJson(column: DbColumn): string {
  return `{"name":${JSON.stringify(column.name)},"dbType":${JSON.stringify(column.dbType)}}`;
}

/**
 * One cell in serde form (`{"kind", "value"}`, bytes as a number array).
 *
 * @param value - The cell.
 * @returns Its JSON text.
 * @throws `PluginError` `internal` for a non-finite float, which JSON cannot carry.
 */
function valueJson(value: DbValue): string {
  switch (value.kind) {
    case "null":
      return `{"kind":"null","value":${JSON.stringify(value.value)}}`;
    case "boolean":
      return `{"kind":"boolean","value":${value.value ? "true" : "false"}}`;
    case "int64":
      return `{"kind":"int64","value":${BigInt(value.value).toString()}}`;
    case "float64":
      if (!Number.isFinite(value.value)) {
        throw PluginError.fromWire("internal", "guest replay payload has a non-finite float");
      }
      // `JSON.stringify(-0)` is `0`; the host writes (and replays) `-0.0`.
      return `{"kind":"float64","value":${Object.is(value.value, -0) ? "-0.0" : JSON.stringify(value.value)}}`;
    case "text":
      return `{"kind":"text","value":${JSON.stringify(value.value)}}`;
    case "bytes":
      return `{"kind":"bytes","value":[${Array.from(value.value).join(",")}]}`;
  }
}

/**
 * A non-negative integer counter as JSON.
 *
 * @param n - The counter.
 * @returns Its decimal text.
 * @throws `PluginError` `internal` when `n` is not a non-negative safe integer.
 */
function uint(n: number): string {
  if (!Number.isSafeInteger(n) || n < 0) {
    throw PluginError.fromWire("internal", `guest replay payload counter ${n} is not a u64`);
  }
  return String(n);
}
