/**
 * `bookclerk-plugin types` — emits a precise `Env` declaration for one
 * `plugin.toml` (the Bookclerk analogue of `wrangler types`).
 *
 * The generated `bookclerk-configuration.d.ts` names every binding the
 * manifest declares so `class Default extends BookclerkEntrypoint<Env>` gets
 * exact property types instead of the loose {@link BookclerkEnv} index
 * signature.
 */

import fs from "node:fs";
import path from "node:path";
import { readManifestText } from "./toml-exact.js";
import {
  validateManifest,
  type Manifest,
  type SettingColumnToml,
  type SettingToml,
} from "./validate.js";

/** Default output filename next to `plugin.toml`. */
export const TYPES_OUTPUT_FILE = "bookclerk-configuration.d.ts";

/** Binding names Bookclerk owns (reject collisions with `[[databases]]`). */
const RESERVED_BINDINGS: ReadonlySet<string> = new Set([
  "CONFIG",
  "SECRETS",
  "EVENTS",
  "WORK_FS",
  "KV",
  "OAUTH",
  "SOCKETS",
  "ORIGIN",
  "NETWORK",
  "HOST_ENV",
  "HOST_FILES",
]);

/**
 * Names a queue producer may never take, as the host checks them. Other
 * collisions (`SOCKETS`, `ORIGIN`, a KV namespace) count only when that
 * binding exists, which the duplicate check below catches.
 */
const RESERVED_QUEUE_BINDINGS: ReadonlySet<string> = new Set([
  "CONFIG",
  "SECRETS",
  "EVENTS",
  "WORK_FS",
  "OAUTH",
  "NETWORK",
  "HOST_ENV",
  "HOST_FILES",
]);

/**
 * Typed `BookclerkEnv` properties: a binding of another kind under one of
 * these names would not compile as `Env extends BookclerkEnv`.
 */
const TYPED_ENV_PROPERTIES: ReadonlyMap<string, string> = new Map([
  ["EVENTS", "EventPublisherBinding"],
  ["WORK_FS", "StorageBinding"],
  ["KV", "KvNamespaceBinding"],
  ["SOCKETS", "SocketsBinding"],
  ["WEBHOOKS", "WebhooksBinding"],
  ["NOTIFY", "NotifyBinding"],
  ["ORIGIN", "OriginBinding"],
  ["AI", "AiBinding"],
  ["LIBRARY", "LibraryBinding"],
  ["ACTIVITY", "ActivityBinding"],
  ["DISCOVER", "DiscoverBinding"],
  ["PATRONS", "PatronsBinding"],
]);

/** One property of the generated `Env` interface. */
interface EnvProperty {
  /** Binding name on `env`. */
  name: string;
  /** TypeScript type expression. */
  type: string;
  /** Doc line rendered above the property. */
  doc: string;
  /** Whether the binding may be absent (rendered as an optional property). */
  optional?: boolean;
}

/**
 * Renders a TypeScript literal type for `[vars]` values.
 *
 * Strings, numbers, and booleans become literal types; everything else is
 * widened to `unknown` so the declaration stays honest.
 *
 * @param value - Parsed TOML value.
 * @returns TypeScript type expression.
 */
function varType(value: unknown): string {
  switch (typeof value) {
    case "string":
      return JSON.stringify(value);
    case "number":
      return Number.isFinite(value) ? String(value) : "number";
    case "boolean":
      return String(value);
    default:
      if (Array.isArray(value)) return "unknown[]";
      if (value && typeof value === "object") return "Record<string, unknown>";
      return "unknown";
  }
}

/**
 * Renders the TypeScript type of one non-secret `[[settings]]` entry.
 *
 * @param spec - Setting declaration.
 * @returns Literal union for enums, otherwise the scalar type; optional
 *   unless a default or `required` guarantees a value.
 */
function settingType(spec: SettingToml): string {
  const base = spec.type === "table" ? rowType(spec.columns ?? []) : scalarType(spec);
  return spec.default !== undefined || spec.required ? base : `${base} | undefined`;
}

/**
 * Renders the TypeScript type of one scalar setting or table column.
 *
 * @param spec - Setting or column declaration.
 * @returns Literal union for enums, otherwise `boolean`, `number` or `string`.
 */
function scalarType(spec: Pick<SettingToml, "type" | "values">): string {
  return spec.type === "bool"
    ? "boolean"
    : spec.type === "integer"
      ? "number"
      : spec.type === "enum"
        ? (spec.values ?? []).map((v) => JSON.stringify(v.id)).join(" | ") || "string"
        : "string";
}

/**
 * Renders the TypeScript type of a `table` setting's rows.
 *
 * @param columns - The table's columns.
 * @returns An array of row objects; a column is optional unless a default or
 *   `required` guarantees the host delivers it.
 */
function rowType(columns: SettingColumnToml[]): string {
  const fields = columns.map((column) => {
    const optional = column.default !== undefined || column.required ? "" : "?";
    return `${propertyKey(column.key)}${optional}: ${scalarType(column)}`;
  });
  return `Array<{ ${fields.join("; ")} }>`;
}

/**
 * Validates and quotes an object key for the emitted interface.
 *
 * @param name - Property name.
 * @returns Bare identifier or a quoted string key.
 */
function propertyKey(name: string): string {
  return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(name) ? name : JSON.stringify(name);
}

/**
 * Computes the `Env` properties for a validated manifest.
 *
 * @param m - Validated manifest.
 * @returns Properties in stable emission order.
 * @throws {Error} When a `[[databases]]` binding collides with a reserved name,
 *   a binding is declared twice, or a binding takes the name of a typed
 *   `BookclerkEnv` property of another kind (a queue named `SOCKETS`).
 */
export function envPropertiesFor(m: Manifest): EnvProperty[] {
  const props: EnvProperty[] = [];
  const vars = m.vars ?? {};
  const configEntries: Array<[string, string]> = Object.keys(vars)
    .sort()
    .map((k) => [k, varType(vars[k])]);
  for (const spec of m.settings ?? []) {
    if (spec.type === "secret") continue;
    configEntries.push([spec.key, settingType(spec)]);
  }
  const configType =
    configEntries.length === 0
      ? "Record<string, unknown>"
      : `{\n${configEntries
          .map(([k, t]) => `    ${propertyKey(k)}: ${t};`)
          .join("\n")}\n    [key: string]: unknown;\n  }`;
  props.push({
    name: "CONFIG",
    type: configType,
    doc: "`[[settings]]` values (defaults merged with the instance document) decoded from the granted config payload.",
  });
  if (m.secrets) {
    props.push({
      name: m.secrets.binding ?? "SECRETS",
      type: "Record<string, string>",
      doc: "`[secrets]` values sealed by the operator (present only when granted).",
    });
  }
  if (m.capabilities?.host_env) {
    const names = m.capabilities.host_env.names ?? [];
    props.push({
      name: "HOST_ENV",
      type: `Partial<Record<${names.map((n) => JSON.stringify(n)).join(" | ") || "string"}, string>>`,
      doc: "`[capabilities.host_env]` values the operator set as `BOOKCLERK_PLUGIN_<ID>__<NAME>` and approved; unset names are absent, and so is the binding when none is set.",
      optional: true,
    });
  }
  if (m.capabilities?.host_files) {
    props.push({
      name: "HOST_FILES",
      type: "Record<string, string>",
      doc: "`[capabilities.host_files]` file contents the host read, keyed by manifest path; unreadable or unapproved files are absent, and so is the binding when none was read.",
      optional: true,
    });
  }
  if ((m.events?.producers?.length ?? 0) > 0) {
    props.push({
      name: "EVENTS",
      type: "EventPublisherBinding",
      doc: `\`[[events.producers]]\` outbox publisher (${(m.events!.producers ?? [])
        .map((p) => p.type)
        .join(", ")}).`,
    });
  }
  const raised = m.notifications?.types ?? [];
  const reports = m.notifier?.delivery_reports ?? [];
  if (raised.length > 0 || reports.length > 0) {
    const uses: string[] = [];
    if (raised.length > 0) {
      const ids = raised.map((t) => t.id).join(", ");
      uses.push(`\`[[notifications.types]]\` raiser (${ids}); the host routes each raise.`);
    }
    if (reports.length > 0) {
      uses.push(`\`[notifier].delivery_reports\` reporter (${reports.join(", ")}).`);
    }
    props.push({ name: "NOTIFY", type: "NotifyBinding", doc: uses.join(" ") });
  }
  if ((m.ai?.calls?.length ?? 0) > 0) {
    props.push({
      name: "AI",
      type: "AiBinding",
      doc: `\`[ai].calls\` model runner (${(m.ai!.calls ?? []).join(", ")}); the host routes each run to the plugin that serves the model.`,
    });
  }
  for (const [binding, type] of [
    ["library", "LibraryBinding"],
    ["activity", "ActivityBinding"],
    ["discover", "DiscoverBinding"],
  ] as const) {
    const parts = Object.keys(m.bindings?.[binding] ?? {});
    if (parts.length === 0) continue;
    props.push({
      name: binding.toUpperCase(),
      type,
      doc: `\`[bindings.${binding}]\` (${parts.join(", ")}); absent until an Administrator approves a part.`,
      optional: true,
    });
  }
  if (m.bindings?.patrons) {
    props.push({
      name: "PATRONS",
      type: "PatronsBinding",
      doc: "`[bindings.patrons]`; absent until an Administrator approves it.",
      optional: true,
    });
  }
  if (m.work_fs) {
    props.push({
      name: m.work_fs.binding ?? "WORK_FS",
      type: "StorageBinding",
      doc: "`[work_fs]` host-granted object storage.",
    });
  }
  for (const kv of m.kv_namespaces ?? []) {
    const namespace = kv.namespace ?? String(kv.binding ?? "KV").toLowerCase();
    props.push({
      name: kv.binding ?? "KV",
      type: "KvNamespaceBinding",
      doc: `\`[[kv_namespaces]]\` durable KV namespace \`${namespace}\` (Workers \`KVNamespace\`-shaped).`,
    });
  }
  for (const bucket of m.buckets ?? []) {
    props.push({
      name: String(bucket.binding),
      type: "StorageBinding",
      doc: "`[[buckets]]` a folder of a storage destination the operator chose (R2-bucket-shaped).",
    });
  }
  for (const dataset of m.metrics?.datasets ?? []) {
    props.push({
      name: String(dataset.binding),
      type: "MetricsDatasetBinding",
      doc: `\`[[metrics.datasets]]\` dataset \`${String(dataset.dataset)}\` (Workers Analytics Engine \`writeDataPoint\`-shaped).`,
    });
  }
  if (m.sockets) {
    props.push({
      name: m.sockets.binding || "SOCKETS",
      type: "SocketsBinding",
      doc: "`[sockets]` host-brokered WebSockets; messages reach `webSocketMessage` / `webSocketClose`.",
    });
  }
  if (m.ingress?.kind === "relay") {
    props.push({
      name: "ORIGIN",
      type: "OriginBinding",
      doc: "The library this relay `[ingress]` plugin serves (present only while it is the active ingress).",
    });
  }
  if (m.oauth) {
    props.push({
      name: m.oauth.binding ?? "OAUTH",
      type: "unknown",
      doc: "`[oauth]` browser sign-in, served by the host (surface reserved).",
    });
  }
  for (const producer of m.queues?.producers ?? []) {
    if (RESERVED_QUEUE_BINDINGS.has(producer.binding)) {
      throw new Error(
        "plugin.toml: [[queues.producers]] binding collides with a Bookclerk binding",
      );
    }
    props.push({
      name: producer.binding,
      type: "QueueBinding",
      doc: `\`[[queues.producers]]\` producer into queue \`${producer.queue}\` (Workers \`Queue\`-shaped \`send\` / \`sendBatch\`).`,
    });
  }
  for (const db of m.databases ?? []) {
    if (RESERVED_BINDINGS.has(db.binding)) {
      throw new Error("plugin.toml: [[databases]] binding collides with a Bookclerk binding");
    }
    props.push({
      name: db.binding,
      type: "DatabaseBinding",
      doc: "`[[databases]]` plugin-owned database (D1-shaped `prepare`/`batch`/`exec`).",
    });
  }
  const seen = new Set<string>();
  for (const p of props) {
    if (seen.has(p.name)) {
      throw new Error("plugin.toml: binding is declared twice");
    }
    seen.add(p.name);
    // The name comes from our own table, not the manifest: the text there can
    // be an oauth name, and an error that includes it is logged as clear text.
    const known = [...TYPED_ENV_PROPERTIES].find(([name]) => name === p.name);
    if (known !== undefined && known[1] !== p.type) {
      const [name, typed] = known;
      throw new Error(
        `plugin.toml: binding \`${name}\` is a ${typed} on BookclerkEnv; rename it so the generated Env compiles`,
      );
    }
  }
  return props;
}

/**
 * Renders the `bookclerk-configuration.d.ts` text for a validated manifest.
 *
 * @param m - Validated manifest.
 * @returns Declaration file contents (ends with a newline).
 * @throws {Error} When binding names collide.
 *
 * @example
 * ```ts
 * const text = renderEnvTypes(parseToml(fs.readFileSync("plugin.toml", "utf8")));
 * ```
 */
export function renderEnvTypes(m: Manifest): string {
  const props = envPropertiesFor(m);
  const used = new Set(props.map((p) => p.type.split(/[^A-Za-z]/)[0]));
  const imports = [
    "BookclerkEnv",
    ...[
      "ActivityBinding",
      "AiBinding",
      "DatabaseBinding",
      "DiscoverBinding",
      "EventPublisherBinding",
      "KvNamespaceBinding",
      "LibraryBinding",
      "MetricsDatasetBinding",
      "NotifyBinding",
      "OriginBinding",
      "PatronsBinding",
      "QueueBinding",
      "SocketsBinding",
      "StorageBinding",
    ].filter((t) => used.has(t)),
  ];
  const lines: string[] = [
    `// Generated by \`bookclerk-plugin types\` from plugin.toml (id=${m.id}). Do not edit.`,
    "// Regenerate after changing [vars], [secrets], [[events.producers]], [[databases]],",
    "// [bindings], [[queues.producers]], [work_fs], [[kv_namespaces]], or [oauth].",
  ];
  lines.push(`import type { ${imports.join(", ")} } from "@bookclerk/plugin-sdk/workerd";`);
  lines.push("");
  lines.push("/**");
  lines.push(` * Bindings the host grants to \`${m.id}\`; use as`);
  lines.push(" * `class Default extends BookclerkEntrypoint<Env>`.");
  lines.push(" */");
  lines.push("export interface Env extends BookclerkEnv {");
  for (const p of props) {
    lines.push(`  /** ${p.doc} */`);
    lines.push(`  ${propertyKey(p.name)}${p.optional === true ? "?" : ""}: ${p.type};`);
  }
  lines.push("}");
  lines.push("");
  return lines.join("\n");
}

/**
 * Generates `bookclerk-configuration.d.ts` beside a plugin's `plugin.toml`.
 *
 * @param pluginDir - Plugin root containing `plugin.toml`.
 * @param outFile - Optional output path (default `<pluginDir>/bookclerk-configuration.d.ts`).
 * @returns Human-readable summary naming the written file.
 * @throws {Error} When the manifest is invalid or bindings collide.
 */
export function generateTypes(pluginDir: string, outFile?: string): string {
  const tomlPath = path.join(pluginDir, "plugin.toml");
  const m = readManifestText(fs.readFileSync(tomlPath, "utf8")).view;
  validateManifest(m);
  const dest = outFile ?? path.join(pluginDir, TYPES_OUTPUT_FILE);
  fs.writeFileSync(dest, renderEnvTypes(m));
  return `wrote ${dest}`;
}
