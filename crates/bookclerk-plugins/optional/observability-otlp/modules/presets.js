/**
 * The platforms the `otlp` plugin knows, as data.
 *
 * Every preset is only values a custom destination could also be given: a
 * base URL (or none, when each account has its own), a path per signal and
 * how the token travels. A signal a platform does not take has no path.
 * Sources: each vendor's OTLP/HTTP ingest documentation, summarized in
 * `docs/server/observability.md`.
 */
/** The OTLP/HTTP default paths. */
const STANDARD = {
    logs: "/v1/logs",
    traces: "/v1/traces",
    metrics: "/v1/metrics",
};
/** Every preset, by the `preset` setting's id. */
export const PRESETS = Object.freeze({
    custom: { label: "Custom", paths: STANDARD, auth: { kind: "bearer" }, tokenRequired: false },
    axiom: {
        label: "Axiom",
        endpoint: "https://api.axiom.co",
        paths: STANDARD,
        auth: { kind: "bearer" },
        tokenRequired: true,
        datasetHeader: {
            logs: "x-axiom-dataset",
            traces: "x-axiom-dataset",
            metrics: "x-axiom-metrics-dataset",
        },
    },
    "better-stack": {
        label: "Better Stack",
        paths: STANDARD,
        auth: { kind: "bearer" },
        tokenRequired: true,
    },
    coralogix: { label: "Coralogix", paths: STANDARD, auth: { kind: "bearer" }, tokenRequired: true },
    datadog: {
        label: "Datadog",
        endpoint: "https://otlp.datadoghq.com",
        paths: STANDARD,
        auth: { kind: "header", name: "dd-api-key" },
        tokenRequired: true,
    },
    dynatrace: {
        label: "Dynatrace",
        paths: STANDARD,
        auth: { kind: "header", name: "authorization", prefix: "Api-Token " },
        tokenRequired: true,
    },
    elastic: {
        label: "Elastic",
        paths: STANDARD,
        auth: { kind: "header", name: "authorization", prefix: "ApiKey " },
        tokenRequired: true,
    },
    "grafana-cloud": {
        label: "Grafana Cloud",
        paths: STANDARD,
        auth: { kind: "basic" },
        tokenRequired: true,
        instanceIdRequired: true,
    },
    honeycomb: {
        label: "Honeycomb",
        endpoint: "https://api.honeycomb.io",
        paths: STANDARD,
        auth: { kind: "header", name: "x-honeycomb-team" },
        tokenRequired: true,
        datasetHeader: {
            logs: "x-honeycomb-dataset",
            traces: "x-honeycomb-dataset",
            metrics: "x-honeycomb-dataset",
        },
    },
    hyperdx: {
        label: "HyperDX",
        paths: STANDARD,
        auth: { kind: "header", name: "authorization" },
        tokenRequired: true,
    },
    loki: {
        label: "Loki",
        paths: { logs: "/otlp/v1/logs" },
        auth: { kind: "none" },
        tokenRequired: false,
    },
    mimir: {
        label: "Grafana Mimir",
        paths: { metrics: "/otlp/v1/metrics" },
        auth: { kind: "none" },
        tokenRequired: false,
    },
    "new-relic": {
        label: "New Relic",
        endpoint: "https://otlp.nr-data.net",
        paths: STANDARD,
        auth: { kind: "header", name: "api-key" },
        tokenRequired: true,
    },
    openobserve: {
        label: "OpenObserve",
        paths: STANDARD,
        auth: { kind: "header", name: "authorization", prefix: "Basic " },
        tokenRequired: true,
    },
    prometheus: {
        label: "Prometheus",
        paths: { metrics: "/api/v1/otlp/v1/metrics" },
        auth: { kind: "none" },
        tokenRequired: false,
    },
    sentry: {
        label: "Sentry",
        paths: STANDARD,
        auth: { kind: "header", name: "x-sentry-auth", prefix: "sentry sentry_key=" },
        tokenRequired: true,
    },
    signoz: {
        label: "SigNoz",
        paths: STANDARD,
        auth: { kind: "header", name: "signoz-ingestion-key" },
        tokenRequired: false,
    },
    "splunk-observability": {
        label: "Splunk Observability Cloud",
        paths: { traces: "/v2/trace/otlp", metrics: "/v2/datapoint/otlp" },
        auth: { kind: "header", name: "x-sf-token" },
        tokenRequired: true,
    },
    "sumo-logic": {
        label: "Sumo Logic",
        paths: STANDARD,
        auth: { kind: "header", name: "x-sumo-token" },
        tokenRequired: false,
    },
    uptrace: {
        label: "Uptrace",
        paths: STANDARD,
        auth: { kind: "header", name: "uptrace-dsn" },
        tokenRequired: true,
    },
    victoriametrics: {
        label: "VictoriaMetrics",
        paths: { metrics: "/opentelemetry/v1/metrics" },
        auth: { kind: "none" },
        tokenRequired: false,
    },
});
