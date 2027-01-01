/** Query only aggregate Worker counters. Never request logs, headers, IPs or search terms. */
const token = process.env["CLOUDFLARE_API_TOKEN"];
const accountTag = process.env["CLOUDFLARE_ACCOUNT_ID"];
const end = Date.now();
const since = new Date(end - 15 * 60 * 1000).toISOString();
const until = new Date(end).toISOString();

/** A metric that may be unavailable with the current plan or deployment token. */
async function metrics(scriptName: string, fields: string) {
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
for (const script of ["bookclerk-catalog", "bookclerk-search-words"]) {
  try {
    const common =
      "sum {requests errors subrequests cpuTimeUs} quantiles {cpuTimeP50 cpuTimeP95 cpuTimeP99}";
    const rows =
      (await metrics(
        script,
        common.replace("cpuTimeUs}", "cpuTimeUs startupCpuTimeUs gcTimeUs}"),
      )) ??
      (await metrics(script, common)) ??
      (await metrics(script, common.replace(" cpuTimeUs", "")));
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
      console.log(JSON.stringify({ script, since, until, ...output }));
    }
  } catch {
    console.log(JSON.stringify({ script, status: "metrics unavailable" }));
  }
}
export {};
