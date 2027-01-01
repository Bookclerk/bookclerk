/** Query only aggregate Worker counters. Never request logs, headers, IPs or search terms. */
import { forecast } from "./forecast.ts";
const token = process.env["CLOUDFLARE_API_TOKEN"];
const accountTag = process.env["CLOUDFLARE_ACCOUNT_ID"];
const end = Date.now();
/** Closed, aggregate-only interval from this workflow’s own measurement step. */
type Window = { name: string; since: string; until: string; count?: number };
const samples = process.env["SAMPLE_WINDOWS"];
const windows: Window[] = samples
  ? JSON.parse(samples)
  : [
      {
        name: "recent",
        since: new Date(end - 15 * 60 * 1000).toISOString(),
        until: new Date(end).toISOString(),
      },
    ];
const measured = new Map<string, number>();

/** A metric that may be unavailable with the current plan or deployment token. */
async function metrics(scriptName: string, fields: string, { since, until }: Window) {
  const query =
    "query Usage($accountTag: string, $scriptName: string, $since: string, $until: string) { viewer { accounts(filter: { accountTag: $accountTag }) { workersInvocationsAdaptive(limit:1,filter:{scriptName:$scriptName,datetime_geq:$since,datetime_leq:$until}) { " +
    fields +
    " } } } }";
  const response = await fetch("https://api.cloudflare.com/client/v4/graphql", {
    method: "POST",
    redirect: "error",
    signal: AbortSignal.timeout(12000),
    headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" },
    body: JSON.stringify({ query, variables: { accountTag, scriptName, since, until } }),
  });
  if (!response.ok) return undefined;
  const value = (await response.json()) as {
    errors?: unknown[];
    data?: {
      viewer?: {
        accounts?: { workersInvocationsAdaptive?: Record<string, Record<string, number>>[] }[];
      };
    };
  };
  if (value.errors?.length) return undefined;
  return value.data?.viewer?.accounts?.[0]?.workersInvocationsAdaptive;
}
for (const sample of windows) {
  const { name, since, until, count } = sample;
  for (const script of ["bookclerk-catalog", "bookclerk-search-words"]) {
    try {
      const common =
        "sum {requests errors subrequests cpuTimeUs} quantiles {cpuTimeP50 cpuTimeP95 cpuTimeP99}";
      const rows =
        (await metrics(
          script,
          common.replace("cpuTimeUs}", "cpuTimeUs startupCpuTimeUs gcTimeUs}"),
          sample,
        )) ??
        (await metrics(script, common, sample)) ??
        (await metrics(script, common.replace(" cpuTimeUs", ""), sample));
      const row = rows?.[0];
      if (!row)
        console.log(
          JSON.stringify({
            script,
            since,
            until,
            status: rows ? "no samples" : "analytics unavailable",
          }),
        );
      else {
        const output: Record<string, number> = {};
        for (const [section, fields] of Object.entries({
          sum: ["requests", "errors", "subrequests", "cpuTimeUs", "startupCpuTimeUs", "gcTimeUs"],
          quantiles: ["cpuTimeP50", "cpuTimeP95", "cpuTimeP99"],
        })) {
          for (const name of fields) {
            const n = row[section]?.[name];
            if (typeof n === "number" && Number.isFinite(n)) output[name] = n;
          }
        }
        console.log(JSON.stringify({ name, script, since, until, ...output }));
        if (
          count &&
          output["requests"] === count &&
          output["errors"] === 0 &&
          output["cpuTimeUs"] !== undefined
        ) {
          measured.set(name + "/" + script, output["cpuTimeUs"] / count / 1000);
        }
      }
    } catch {
      console.log(JSON.stringify({ script, status: "metrics unavailable" }));
    }
  }
}
if (samples) {
  const title = measured.get("title/bookclerk-catalog");
  const records = measured.get("records/bookclerk-catalog");
  const hybrid = measured.get("hybrid/bookclerk-catalog");
  const words = measured.get("hybrid/bookclerk-search-words");
  if (title === undefined || records === undefined || hybrid === undefined || words === undefined) {
    console.log("CPU sample unavailable or traffic differs from probe count. Skipping forecast.");
  } else {
    console.log(JSON.stringify({ title, records, hybrid, words, unit: "mean CPU ms" }));
    for (const row of forecast(title, records, hybrid + words)) console.log(JSON.stringify(row));
  }
}
