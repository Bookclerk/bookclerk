#!/usr/bin/env bash
# Drain up to ten batches. Keep each batch pending until filing succeeds.
set -euo pipefail
batch=$(mktemp -d)
trap 'rm -rf "$batch"' EXIT
request() {
  printf 'header = "Authorization: Bearer %s"\n' "$REPORT_API_KEY" |
    curl --config - --fail --silent --show-error --max-time 180 "$@"
}
for (( pass=1; pass<=10; pass++ )); do
  request "$COLLECTOR_BASE_URL/report?queue=1&unfiled=1&baseline_version=$BASELINE_TAG" > "$batch/report.json"
  # Only a queue-aware Worker can issue a batch receipt. Never turn the
  # timestamp from an older Worker into a sequence acknowledgement.
  jq -e '.ok == true and (.queue_through | type == "number") and (.examined | type == "number")' "$batch/report.json" >/dev/null
  jq -c '{examined,count,oldest_pending_ms,truncated}' "$batch/report.json"
  if jq -e '.queue_through == 0' "$batch/report.json" >/dev/null; then exit 0; fi
  if jq -e '.count > 0' "$batch/report.json" >/dev/null; then
    tools/diagnostics-collector/scripts/triage-and-file.sh "$batch/report.json"
  fi
  jq -c '{since: .queue_through, after: ""}' "$batch/report.json" > "$batch/receipt.json"
  request -H 'Content-Type: application/json' --data-binary "@$batch/receipt.json" "$COLLECTOR_BASE_URL/report/cursor?queue=1" >/dev/null
  if jq -e '.truncated == false' "$batch/report.json" >/dev/null; then exit 0; fi
done
echo "Batch limit reached; pending reports continue on the next run."
