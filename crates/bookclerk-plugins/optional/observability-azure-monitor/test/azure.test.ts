/** Planning a request and a sign-in from the settings. */

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  MissingEndpointError,
  SettingsError,
  resolveTarget,
  sendableSignals,
  signInOf,
  type Settings,
} from "../src/azure.ts";

/** A rule's immutable ID. */
const DCR = "dcr-0123456789abcdef0123456789abcdef";
/** A logs ingestion endpoint. */
const LOGS = "https://my-dce-a1b2.eastus-1.ingest.monitor.azure.com";
/** A metrics ingestion endpoint. */
const METRICS = "https://my-dce-a1b2.eastus-1.metrics.ingest.monitor.azure.com";
/** A GUID. */
const GUID = "11111111-2222-3333-4444-555555555555";

/** Settings that send every signal. */
const ALL: Settings = { dcrId: DCR, logsEndpoint: LOGS, metricsEndpoint: METRICS };

test("each signal goes to its stream on its endpoint", () => {
  assert.deepEqual(resolveTarget(ALL, "logs", "ua"), {
    url: `${LOGS}/datacollectionRules/${DCR}/streams/Microsoft-OTLP-Logs/otlp/v1/logs`,
    headers: [["user-agent", "ua"]],
    attributes: [],
  });
  assert.equal(
    resolveTarget(ALL, "traces", "ua").url,
    `${LOGS}/datacollectionRules/${DCR}/streams/Microsoft-OTLP-Traces/otlp/v1/traces`,
  );
  assert.equal(
    resolveTarget(ALL, "metrics", "ua").url,
    `${METRICS}/datacollectionRules/${DCR}/streams/Custom-Metrics-Otel/otlp/v1/metrics`,
  );
  assert.equal(
    resolveTarget({ ...ALL, metricsStream: " Custom-Metrics-Books " }, "metrics", "").url,
    `${METRICS}/datacollectionRules/${DCR}/streams/Custom-Metrics-Books/otlp/v1/metrics`,
  );
});

test("an Application Insights application ID becomes a resource attribute", () => {
  for (const signal of ["logs", "traces", "metrics"] as const) {
    assert.deepEqual(resolveTarget({ ...ALL, applicationId: ` ${GUID} ` }, signal, "").attributes, [
      ["microsoft.applicationId", GUID],
    ]);
  }
  assert.throws(
    () => resolveTarget({ ...ALL, applicationId: "InstrumentationKey=x" }, "logs", ""),
    /application_id must be a GUID/,
  );
});

test("endpoints are read leniently and checked strictly", () => {
  const bare = {
    ...ALL,
    logsEndpoint: "My-DCE-a1b2.EastUS-1.ingest.monitor.azure.com/",
    dcrId: DCR.toUpperCase().replace("DCR", "dcr"),
  };
  assert.equal(
    resolveTarget(bare, "logs", "").url,
    `${LOGS}/datacollectionRules/${DCR}/streams/Microsoft-OTLP-Logs/otlp/v1/logs`,
  );
  for (const logsEndpoint of [
    "http://x.eastus-1.ingest.monitor.azure.com",
    "https://evil.example/ingest.monitor.azure.com",
    "https://x.ingest.monitor.azure.com.evil.example",
    "https://ingest.monitor.azure.com",
    "https://x.eastus-1.ingest.monitor.azure.com/path",
    "https://x..ingest.monitor.azure.com",
    "https://x.eastus-1.ingest.monitor.azure.com:444",
  ]) {
    assert.throws(
      () => resolveTarget({ ...ALL, logsEndpoint }, "logs", ""),
      SettingsError,
      logsEndpoint,
    );
  }
  assert.throws(
    () => resolveTarget({ ...ALL, logsEndpoint: METRICS }, "logs", ""),
    /is a metrics endpoint/,
  );
  assert.throws(
    () => resolveTarget({ ...ALL, metricsEndpoint: LOGS }, "metrics", ""),
    /metrics_endpoint must be/,
  );
  assert.throws(() => resolveTarget({ ...ALL, logsEndpoint: 5 }, "logs", ""), /must be text/);
});

test("the rule and the metrics stream are checked", () => {
  assert.throws(() => resolveTarget({ ...ALL, dcrId: " " }, "logs", ""), /set dcr_id/);
  assert.throws(() => resolveTarget({ ...ALL, dcrId: "dcr-123" }, "logs", ""), /immutable ID/);
  for (const metricsStream of [
    "Microsoft-OTLP-Logs",
    "Custom-Metrics-",
    "Custom-Metrics-1x",
    "Custom-Metrics-a/b",
  ]) {
    assert.throws(() => resolveTarget({ ...ALL, metricsStream }, "metrics", ""), /metrics_stream/);
  }
});

test("a signal without its endpoint is not sent", () => {
  assert.throws(() => resolveTarget({ dcrId: DCR }, "traces", ""), MissingEndpointError);
  assert.deepEqual(sendableSignals(ALL), ["logs", "traces", "metrics"]);
  assert.deepEqual(sendableSignals({ dcrId: DCR, logsEndpoint: LOGS }), ["logs", "traces"]);
  assert.deepEqual(sendableSignals({ dcrId: DCR, metricsEndpoint: METRICS }), ["metrics"]);
  assert.throws(() => sendableSignals({ dcrId: DCR }), /logs_endpoint, metrics_endpoint or both/);
  assert.throws(() => sendableSignals({ logsEndpoint: LOGS }), /set dcr_id/);
  assert.throws(() => sendableSignals({ ...ALL, metricsStream: "x" }), /metrics_stream/);
});

test("the sign-in is an app registration or the managed identity", () => {
  assert.deepEqual(signInOf({}), { kind: "managedIdentity", clientId: undefined });
  assert.deepEqual(signInOf({ clientId: GUID.toUpperCase() }), {
    kind: "managedIdentity",
    clientId: GUID,
  });
  assert.deepEqual(
    signInOf({ tenantId: "Contoso.onmicrosoft.com", clientId: GUID, clientSecret: "s3cret" }),
    {
      kind: "clientSecret",
      tenantId: "contoso.onmicrosoft.com",
      clientId: GUID,
      clientSecret: "s3cret",
    },
  );
  assert.equal(
    signInOf({ tenantId: GUID, clientId: GUID, clientSecret: "s" }).kind,
    "clientSecret",
  );
  assert.throws(() => signInOf({ tenantId: GUID }), /together/);
  assert.throws(() => signInOf({ clientSecret: "s", clientId: GUID }), /together/);
  assert.throws(() => signInOf({ clientId: "app" }), /client_id must be a GUID/);
  for (const tenantId of ["../common", "contoso", "a/b.com", "x".repeat(300) + ".com"]) {
    assert.throws(
      () => signInOf({ tenantId, clientId: GUID, clientSecret: "s" }),
      /tenant_id/,
      tenantId,
    );
  }
});
