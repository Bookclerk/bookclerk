// GitHub Actions uses only Wrangler's loopback port. Never send a credential
// to a redirect, and never print request bodies, headers, URLs or errors.
import { setTimeout as delay } from "node:timers/promises";
import {
  PODCAST_CASES,
  CONTROLS,
  PUBLIC_CASES,
  shelfProbe,
  type Observation,
  type ReplayCase,
} from "../preview-cases.ts";

/** One local Wrangler listener, independent of the public bot's address. */
const ORIGIN = "http://127.0.0.1:8787/replay/";

/** Wall times as observed through the development proxy. */
interface Sample extends Observation {
  /** First line received. */
  readonly firstMs: number;
  /** Last line received. */
  readonly elapsedMs: number;
}

/** Forward only bounded integer counts. A preview response may never inject text into CI. */
function validCount(value: unknown, limit: number): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= limit;
}

/**
 * Measures one response, reading the initial acknowledgement separately.
 *
 * @param name - Fixed scenario.
 * @param secret - Single-run preview credential.
 * @param send - Local proxy transport.
 * @returns Safe observations only.
 * @throws Error on a failed or incomplete response.
 */
async function measure(name: ReplayCase, secret: string, send: typeof fetch): Promise<Sample> {
  const start = performance.now();
  const response = await send(ORIGIN + name, {
    method: "POST",
    redirect: "error",
    headers: { "x-stage-key": secret },
    signal: AbortSignal.timeout(30_000),
  });
  if (response.status !== 200 || response.body === null) throw new Error("unavailable");
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let text = "";
  let firstMs: number | undefined;
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    text += decoder.decode(value, { stream: true });
    if (text.length > 1024) {
      await reader.cancel();
      throw new Error("oversize");
    }
    if (text.includes("\n")) firstMs ??= Math.round(performance.now() - start);
  }
  const [head, tail, ...more] = text.trim().split("\n");
  if (firstMs === undefined || !head || !tail || more.length) throw new Error("incomplete");
  const {
    ok,
    miss,
    unloaded,
    blocked,
    meaning,
    calls,
    steps,
    details,
    covers,
    complete,
    relevant,
    catalogMs,
    ackMs,
    totalMs,
  } = JSON.parse(tail) as Observation;
  if (
    typeof ok !== "boolean" ||
    typeof miss !== "boolean" ||
    typeof blocked !== "boolean" ||
    typeof meaning !== "boolean" ||
    !["none", "titles", "unavailable", "unexpected"].includes(unloaded) ||
    ![calls, catalogMs, ackMs, totalMs].every((n) => Number.isSafeInteger(n) && n >= 0) ||
    (JSON.parse(head) as { ackMs: unknown }).ackMs !== ackMs
  )
    throw new Error("invalid observation");
  return {
    ok,
    miss,
    unloaded,
    blocked,
    meaning,
    calls,
    ...(shelfProbe(name) &&
    Array.isArray(steps) &&
    steps.length <= 4 &&
    steps.every((n) => Number.isSafeInteger(n) && Number(n) >= 0)
      ? {
          steps: steps.map(Number),
          ...(validCount(details, 25) && validCount(covers, details) ? { details, covers } : {}),
          ...(validCount(complete, 5) && validCount(relevant, 5) ? { complete, relevant } : {}),
        }
      : {}),
    catalogMs,
    ackMs,
    totalMs,
    firstMs,
    elapsedMs: Math.round(performance.now() - start),
  };
}

/**
 * Nearest-rank summaries in milliseconds.
 *
 * @param times - Collected durations.
 * @returns First observation, p50, p95 and p99, or undefined if none.
 */
function summary(times: number[]) {
  if (!times.length) return undefined;
  const first = times[0];
  times.sort((a, b) => a - b);
  const pct = (p: number) => times[Math.ceil(p * times.length) - 1];
  return { first, p50: pct(0.5), p95: pct(0.95), p99: pct(0.99) };
}

/**
 * Runs five rounds of real reads and one pass over the synthetic controls.
 *
 * @param secret - Single-run preview secret.
 * @param send - Local proxy transport.
 * @param log - Receives aggregate fields only.
 * @param podcasts - Include the post-deployment podcast binding checks.
 * @returns True if the replay completed with all checks passing.
 */
export async function replaySearch(
  secret: string,
  send: typeof fetch,
  log: (text: string) => void,
  podcasts = true,
): Promise<boolean> {
  if (!/^[a-f0-9]{64}$/.test(secret)) return false;
  for (let attempt = 0; attempt < 15; attempt++) {
    const ping = await send(ORIGIN + "unsigned", {
      method: "POST",
      redirect: "error",
      signal: AbortSignal.timeout(4000),
    }).catch(() => undefined);
    await ping?.body?.cancel();
    if (ping?.status === 404) break;
    if (attempt === 14 || ping?.ok) return false;
    await delay(3000);
  }
  const extra = podcasts ? PODCAST_CASES : [];
  const runs = new Map<ReplayCase, Sample[]>();
  for (const name of [
    ...Array.from({ length: 5 }, () => PUBLIC_CASES).flat(),
    ...extra,
    ...CONTROLS,
  ]) {
    const result = await measure(name, secret, send).catch(() => undefined);
    if (result) runs.set(name, [...(runs.get(name) ?? []), result]);
  }
  let passed = true;
  for (const name of [...PUBLIC_CASES, ...extra, ...CONTROLS]) {
    const list = runs.get(name) ?? [];
    const attempts = PUBLIC_CASES.some((entry) => entry === name) ? 5 : 1;
    const failures =
      attempts - list.filter((r) => r.ok && !r.blocked && r.unloaded === "none").length;
    const misses = list.filter((r) => r.miss).length;
    const late = list.filter((r) => r.ackMs >= 2000).length;
    log(
      JSON.stringify({
        name,
        ...(shelfProbe(name)
          ? {
              calls: list[0]?.calls,
              completedMs: list[0]?.steps,
              details: list[0]?.details,
              covers: list[0]?.covers,
              complete: list[0]?.complete,
              relevant: list[0]?.relevant,
            }
          : {}),
        attempts,
        failures,
        misses,
        blocked: list.filter((r) => r.blocked).length,
        semantic: list.filter((r) => r.meaning).length,
        notLoaded: list.filter((r) => r.unloaded !== "none").length,
        titlesOnly: list.filter((r) => r.unloaded === "titles").length,
        unavailable: list.filter((r) => r.unloaded === "unavailable").length,
        late,
        firstLineMs: summary(list.map((r) => r.firstMs)),
        wallMs: summary(list.map((r) => r.elapsedMs)),
        ackMs: summary(list.map((r) => r.ackMs)),
        totalMs: summary(list.map((r) => r.totalMs)),
        catalogMs: summary(list.filter((r) => r.calls > 0).map((r) => r.catalogMs)),
      }),
    );
    if (failures || late) passed = false;
  }
  return passed;
}

if (import.meta.filename !== undefined && process.argv[1] === import.meta.filename) {
  const ok = await replaySearch(
    process.env["STAGE_KEY"] ?? "",
    fetch,
    console.log,
    process.env["PODCAST_REPLAY"] === "1",
  ).catch(() => false);
  if (!ok) throw new Error("Discord replay failed. Check the aggregate results.");
}
