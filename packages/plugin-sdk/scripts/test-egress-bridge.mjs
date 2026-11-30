// Corpus replay for the egress bridge's host gate (`allowsFetch`,
// `allowsRedirectTo`, `allowsTcp` and `canonicalSocketHost` in
// `bridge/egress.js`) against the Rust `EgressPolicy`, the reference the
// native mediator enforces.
//
// `egress_bridge_vectors.json` holds the Rust verdicts for every probe of
// every seed in `fuzz/corpus/egress_bridge/`; the `bookclerk-workerd` test
// `egress_bridge_vectors_are_current` writes it from the shared oracle
// (`fuzz/oracles/egress_bridge.rs`) and fails when it is stale. The
// `egress_bridge` fuzz target runs the same check coverage-guided, with the
// bridge in an embedded JavaScript engine. The bridge here is the same file
// as `crates/bookclerk-workerd/bridge/egress.js` (the workerd pin sync check
// keeps the copies identical).
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const bridgePath = path.join(here, "..", "bridge", "egress.js");
const vectorsPath = path.join(here, "egress_bridge_vectors.json");

/**
 * Loads the bridge's gate functions without the workerd-only socket import
 * (the source is this repository's own file).
 *
 * @returns {{ allowsFetch: Function, allowsRedirectTo: Function, allowsTcp: Function, canonicalSocketHost: Function }} The gate.
 */
function loadBridge() {
  const source = fs.readFileSync(bridgePath, "utf8");
  const importLine = 'import { connect } from "cloudflare:sockets";';
  if (!source.includes(importLine) || !source.includes("export default {")) {
    throw new Error("egress.js changed shape; update test-egress-bridge.mjs");
  }
  const body = source
    .replace(importLine, "const connect = () => { throw new Error('no sockets'); };")
    .replace("export default {", "const bridgeDefault = {");
  const factory = new Function(
    `${body}\nreturn { allowsFetch, allowsRedirectTo, allowsTcp, canonicalSocketHost };`,
  );
  return factory();
}

/**
 * The fetch hostname Node's URL parser gives a host, as workerd's gives it
 * (WHATWG host parsing, which the oracle models with the `url` crate).
 *
 * @param {string} host - Probe host as derived.
 * @returns {string | null} The hostname, or null when no URL names it.
 */
function fetchHost(host) {
  // A host never holds URL structure; the host parser refuses these too.
  if (/[@/?#\\]/.test(host)) return null;
  const literal = host.includes(":") && !host.startsWith("[") ? `[${host}]` : host;
  try {
    return new URL(`http://${literal}/`).hostname;
  } catch {
    return null;
  }
}

const gate = loadBridge();
const seeds = JSON.parse(fs.readFileSync(vectorsPath, "utf8"));
let failures = 0;
let probes = 0;

/**
 * Records one disagreement.
 *
 * @param {string} label - Seed and probe.
 * @param {string} what - The check that failed.
 * @param {unknown} detail - Values to print.
 */
function fail(label, what, detail) {
  failures += 1;
  console.error(`FAIL ${label}: ${what}`, JSON.stringify(detail));
}

for (const { seed, policy, probes: list } of seeds) {
  const maxRedirects = Number(policy.maxRedirects ?? 10);
  for (const p of list) {
    probes += 1;
    const label = `${seed} ${JSON.stringify(p.host)}:${p.port}`;
    // The Rust model of the URL parser and of `canonicalSocketHost` is the
    // one the vectors were written with; both must match the real ones,
    // except that a newer parser may accept a raw host the model refuses
    // (IDNA rules for `xn--` labels changed between Node releases). Such a
    // host reaches the gate as written, so the gate is held to the Rust
    // policy's verdicts on the raw host instead.
    const node = fetchHost(p.host);
    const socket = gate.canonicalSocketHost(p.host);
    const lenient = (seen, modelled) =>
      modelled == null && seen != null && seen === p.host.toLowerCase();
    const lenientFetch = lenient(node, p.fetch);
    const lenientSocket = lenient(socket, p.socket);
    if (node !== p.fetch && !lenientFetch) {
      fail(label, "fetch hostname", { node, rust: p.fetch });
    }
    if (socket !== p.socket && !lenientSocket) {
      fail(label, "socket hostname", { js: socket, rust: p.socket });
    }
    if (lenientFetch || lenientSocket) {
      const wide = {
        initial: lenientFetch && gate.allowsFetch(node, p.port, policy),
        redirect: lenientFetch && gate.allowsRedirectTo(node, p.port, p.hop, policy, maxRedirects),
        tcp: lenientSocket && gate.allowsTcp(socket, p.port, policy),
      };
      for (const key of ["initial", "redirect", "tcp"]) {
        if (wide[key] && !p.rust_raw[key]) {
          fail(label, `${key} wider than Rust on a host only Node parses`, {
            wide,
            rust: p.rust_raw,
          });
        }
      }
    }
    const js = {
      initial: p.fetch != null && gate.allowsFetch(p.fetch, p.port, policy),
      redirect:
        p.fetch != null && gate.allowsRedirectTo(p.fetch, p.port, p.hop, policy, maxRedirects),
      tcp: p.socket != null && gate.allowsTcp(p.socket, p.port, policy),
    };
    for (const key of ["initial", "redirect", "tcp"]) {
      if (js[key] && !p.rust[key]) fail(label, `${key} wider than Rust`, { js, rust: p.rust });
    }
    if (js.tcp && !p.rust_raw.tcp) fail(label, "tcp wider than Rust on the raw host", p);
    if (p.exact) {
      if (js.initial !== p.rust.initial || js.redirect !== p.rust.redirect) {
        fail(label, "fetch verdicts differ on a hostname", { js, rust: p.rust });
      }
      if (p.socket != null && js.tcp !== p.rust.tcp) {
        fail(label, "tcp verdicts differ on a hostname", { js, rust: p.rust });
      }
    }
  }
}

// The connect gate: the STARTTLS suffix comes off before the grant is
// checked, goes back on the dial, and never appears in a refusal.
{
  const source = fs.readFileSync(bridgePath, "utf8");
  const dials = [];
  const body = source
    .replace(
      'import { connect } from "cloudflare:sockets";',
      "const connect = (address) => { __dials.push(address); return __outbound(); };",
    )
    .replace("export default {", "const bridgeDefault = {");
  const outbound = () => ({
    opened: Promise.resolve({}),
    readable: new ReadableStream({ start: (c) => c.close() }),
    writable: new WritableStream(),
  });
  const bridge = new Function("__dials", "__outbound", `${body}\nreturn bridgeDefault;`)(
    dials,
    outbound,
  );
  const env = {
    EGRESS_POLICY: {
      mode: "outbound",
      tcp: [{ host: "mail.example.com", ports: [587] }],
    },
  };
  const inbound = (authority) => ({
    opened: Promise.resolve({ localAddress: authority }),
    readable: new ReadableStream({ start: (c) => c.close() }),
    writable: new WritableStream(),
    close: async () => undefined,
  });
  const suffix = ".starttls.bookclerk.invalid";
  for (const [authority, want] of [
    [`mail.example.com${suffix}:587`, `mail.example.com${suffix}`],
    [`Mail.Example.com.STARTTLS.Bookclerk.Invalid:587`, `mail.example.com${suffix}`],
    [`mail.example.com:587`, "mail.example.com"],
  ]) {
    dials.length = 0;
    await bridge.connect(inbound(authority), env);
    probes += 1;
    if (dials.length !== 1 || dials[0].hostname !== want || dials[0].port !== 587) {
      fail(authority, "connect dialed the wrong host", dials);
    }
  }
  // A host that is only the suffix, or has an empty label before it, is not
  // framed: it is judged (and named) as written.
  for (const [authority, pattern, framed] of [
    [`other.example.com${suffix}:587`, /`other\.example\.com:587` is not in/, true],
    [`mail.example.com${suffix}:25`, /`mail\.example\.com:25` is not in/, true],
    [`${suffix.slice(1)}:587`, /not in capabilities/, false],
    [`mail.example.com.${suffix}:587`, /not in capabilities/, false],
    [`::1${suffix}:587`, /TLS to an IPv6 literal/, true],
    [`127.0.0.1${suffix}:587`, /`127\.0\.0\.1:587` is not in/, true],
  ]) {
    dials.length = 0;
    probes += 1;
    try {
      await bridge.connect(inbound(authority), env);
      fail(authority, "connect was allowed", dials);
    } catch (err) {
      const message = String(err?.message ?? err);
      if (!pattern.test(message)) fail(authority, "unexpected refusal", message);
      if (framed && message.toLowerCase().includes(suffix)) {
        fail(authority, "refusal names the suffix", message);
      }
      if (dials.length !== 0) fail(authority, "refused connect still dialed", dials);
    }
  }
}

if (seeds.length === 0 || probes === 0) throw new Error("empty egress_bridge_vectors.json");
if (failures > 0) {
  console.error(`${failures} of ${probes} egress bridge probes disagree with the Rust policy`);
  process.exit(1);
}
console.log(
  `egress bridge: ${probes} probes across ${seeds.length} seeds agree with the Rust policy`,
);
