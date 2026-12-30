/**
 * Seeded mutation fuzzing of the theme check, as the fuzzing ADR asks of a
 * boundary outside the Rust workspace (docs/adr/untrusted-input-fuzzing.md,
 * decision 6). `test-tools.mjs` runs it after the shared cases; the Python
 * SDK's `tests/test_theme_fuzz.py` holds its own check to the same oracle.
 *
 * Seeds: `theme-cases.json` and `fuzz/corpus/theme_package/`. Oracle:
 *
 * - a `theme.json` is accepted only when it fits the published JSON schema
 *   (`crates/bookclerk-theme/schema/theme.json`), its fonts, description and
 *   paths fit a grammar written here, and its text is readable by this
 *   file's own WCAG formula. It is refused for its shape only when it does
 *   not fit, and for a contrast only when the formula finds the same number;
 * - a logo put together here gives the answer its parts call for, and an
 *   accepted one with any byte changed, added or cut is not well formed.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * input.
 */
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { crc32 } from "node:zlib";

const root = path.join(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const { checkTheme, logoProblem } = await import("../dist/tools/theme.js");
const { CLASSIC_THEME } = await import("../dist/tools/theme-classic.js");

const ITERATIONS = Number(process.env.FUZZ_ITERATIONS ?? 6000);
let state = Number(process.env.FUZZ_SEED ?? 0x7e3e) | 1;

/**
 * The next number of the xorshift32 sequence, from 0 up to 1.
 *
 * @returns {number} The number.
 */
function rand() {
  state ^= state << 13;
  state ^= state >>> 17;
  state ^= state << 5;
  return (state >>> 0) / 2 ** 32;
}
const int = (low, high) => low + Math.floor(rand() * (high - low + 1));
const pick = (list) => list[int(0, list.length - 1)];

// --- The oracle for theme.json -------------------------------------------

const schema = JSON.parse(
  fs.readFileSync(path.join(root, "crates/bookclerk-theme/schema/theme.json"), "utf8"),
);

/**
 * Whether `value` fits `rule`, for the JSON schema keywords the theme schema uses.
 *
 * @param {unknown} value - A JSON value.
 * @param {Record<string, any>} rule - A rule of the schema.
 * @returns {boolean} True when it fits.
 */
function fits(value, rule) {
  if (rule.$ref) return fits(value, schema.$defs[rule.$ref.split("/").pop()]);
  if ("const" in rule) return value === rule.const;
  if (rule.enum) return rule.enum.includes(value);
  switch (rule.type) {
    case "string": {
      if (typeof value !== "string") return false;
      const length = Array.from(value).length;
      return (
        length >= (rule.minLength ?? 0) &&
        length <= (rule.maxLength ?? Infinity) &&
        (!rule.pattern || new RegExp(rule.pattern, "u").test(value))
      );
    }
    case "integer":
      return Number.isInteger(value) && value >= rule.minimum && value <= rule.maximum;
    case "array":
      return (
        Array.isArray(value) &&
        value.length >= rule.minItems &&
        value.length <= rule.maxItems &&
        value.every((item) => fits(item, rule.items))
      );
    case "object":
      return (
        Object.prototype.toString.call(value) === "[object Object]" &&
        (rule.required ?? []).every((key) => Object.hasOwn(value, key)) &&
        Object.entries(value).every(
          ([key, item]) => Object.hasOwn(rule.properties, key) && fits(item, rule.properties[key]),
        )
      );
    default:
      throw new Error(`the oracle does not know ${JSON.stringify(rule)}`);
  }
}

const GENERIC = ["serif", "sans-serif", "monospace"];
const LETTERS = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

/**
 * Whether a font list holds nothing CSS could read as more than names.
 *
 * @param {string[]} names - The list.
 * @returns {boolean} True when every name is plain and the last is generic.
 */
function plainFonts(names) {
  const reserved = "inherit initial unset revert revert-layer default none".split(" ");
  return (
    GENERIC.includes(names.at(-1)) &&
    names.every(
      (name) =>
        name === "-apple-system" ||
        (name !== "" &&
          [...name].every((c) => `${LETTERS}0123456789 -`.includes(c)) &&
          LETTERS.includes(name[0]) &&
          !" -".includes(name.at(-1)) &&
          !reserved.includes(name.toLowerCase())),
    )
  );
}

/**
 * Whether a description is one line that reads as it is written.
 *
 * @param {string} label - The description.
 * @returns {boolean} True when it does.
 */
function plainLabel(label) {
  return (
    label.trim() !== "" &&
    [...label].every((c) => {
      const code = c.codePointAt(0);
      return !(
        code < 0x20 ||
        (code >= 0x7f && code < 0xa0) ||
        [0x61c, 0x200e, 0x200f].includes(code) ||
        (code >= 0x2028 && code <= 0x202e) ||
        (code >= 0x2066 && code <= 0x2069)
      );
    })
  );
}

/**
 * Whether a logo path stays in the package.
 *
 * @param {string} file - The path.
 * @returns {boolean} True when it does.
 */
function insidePackage(file) {
  return file
    .split("/")
    .every(
      (part) =>
        part !== "" &&
        part[0] !== "." &&
        [...part].every((c) => `${LETTERS}0123456789._-`.includes(c)),
    );
}

/**
 * Whether a parsed document has the right shape, colours aside.
 *
 * @param {any} document - The parsed document.
 * @returns {boolean} True when it fits the format.
 */
function wellShaped(document) {
  if (!fits(document, schema)) return false;
  const { typography = {}, email = {}, logos } = document;
  const stacks = [typography.heading, typography.body, email.heading, email.body];
  return (
    stacks.every((names) => names === undefined || plainFonts(names)) &&
    (logos === undefined ||
      (plainLabel(logos.alt) &&
        insidePackage(logos.light) &&
        insidePackage(logos.dark ?? logos.light)))
  );
}

/** The `light` colour an email colour follows. */
const FOLLOWS = {
  mutedText: "textSoft",
  accent: "attention",
  line: "panelStrong",
  buttonBackground: "text",
  buttonText: "page",
};

/**
 * The colour a document gives a role, written like `light.page`.
 *
 * @param {any} document - A document of the right shape.
 * @param {string} at - The role.
 * @returns {string} A lower-case `#rrggbb`.
 */
function colorOf(document, at) {
  const [section, role] = at.split(".");
  const own = document[section]?.[role];
  if (own !== undefined) return own.toLowerCase();
  if (section === "email") {
    const web = `light.${FOLLOWS[role] ?? role}`;
    const followed = colorOf(document, web);
    if (followed !== colorOf({}, web)) return followed;
  }
  return CLASSIC_THEME[section][role];
}

/**
 * WCAG contrast of `top`, at `share` opacity, on `under`.
 *
 * @param {string} top - The colour on top.
 * @param {string} under - The colour behind it.
 * @param {number} share - The opacity of `top`, 0 to 1.
 * @returns {number} The ratio, 1 to 21.
 */
function contrastOf(top, under, share = 1) {
  const bytes = (color) => [...Buffer.from(color.slice(1), "hex")];
  const light = (color) => {
    const [r, g, b] = color.map((c) =>
      c / 255 <= 0.04045 ? c / 255 / 12.92 : Math.pow((c / 255 + 0.055) / 1.055, 2.4),
    );
    return r * 0.2126 + g * 0.7152 + b * 0.0722 + 0.05;
  };
  const back = bytes(under);
  const front = bytes(top).map((c, i) => c * share + back[i] * (1 - share));
  const ratio = light(front) / light(back);
  return Math.max(ratio, 1 / ratio);
}

/** Text, what it sits on and its opacity where faded; every pair needs 4.5. */
const READABLE = [
  ...["light", "dark"].flatMap((mode) =>
    ["page", "bar", "card", "cardInset", "control", "panel", "panelStrong"].flatMap((on) =>
      (on === "panelStrong" ? ["text"] : ["text", "accentText", "attentionText"]).map((role) => [
        `${mode}.${role}`,
        `${mode}.${on}`,
      ]),
    ),
  ),
  ...["page", "bar", "panel"].flatMap((on) =>
    ["text", "textSoft", "accent"].map((role) => [`player.${role}`, `player.${on}`]),
  ),
  ...["page", "bar", "panel"].flatMap((on) => [
    ["player.text", `player.${on}`, 0.85],
    ["player.textSoft", `player.${on}`, 0.8],
  ]),
  ["email.text", "email.page"],
  ["email.text", "email.card"],
  ["email.mutedText", "email.card"],
  ["email.buttonText", "email.buttonBackground"],
];

/**
 * Holds the check to the oracle for one file; returns how it went.
 *
 * @param {Buffer} bytes - The file.
 * @returns {string} `accepted`, or what it was refused for.
 */
function checkDocument(bytes) {
  let refusal = null;
  let files = [];
  try {
    files = checkTheme(bytes, "Fuzzed", () => logo);
  } catch (err) {
    refusal = err.message;
  }
  let document;
  try {
    const text = bytes.toString("utf8");
    assert.ok(Buffer.from(text, "utf8").equals(bytes));
    document = JSON.parse(text);
    // `JSON.stringify` writes half of a surrogate pair as an escape.
    assert.ok(!/(?<!\\)(?:\\\\)*\\ud[89a-f]/.test(JSON.stringify(document)));
  } catch {
    document = undefined;
  }
  const shaped = bytes.length <= 16384 && document !== undefined && wellShaped(document);
  if (refusal === null) {
    assert.ok(shaped, "accepted a document that does not fit the format");
    for (const [text, on, share] of READABLE) {
      const found = contrastOf(colorOf(document, text), colorOf(document, on), share);
      // A hair under, for the two formulas' rounding.
      assert.ok(found >= 4.499, `accepted ${text} on ${on} at ${found}`);
    }
    const { light, dark = light } = document.logos ?? {};
    assert.deepEqual(files, light === undefined ? [] : [...new Set([light, dark])]);
    return "accepted";
  }
  const low =
    /^(\S+): contrast with (\S+?)(?: at (\d+)% opacity)? is ([\d.]+), needs ([\d.]+)$/.exec(
      refusal,
    );
  if (low) {
    const [, text, on, percent = "100", said, needed] = low;
    const found = contrastOf(colorOf(document, text), colorOf(document, on), percent / 100);
    assert.ok(Math.abs(found - Number(said)) < 0.0051, `${refusal}, but it is ${found}`);
    assert.ok(found < Number(needed) + 1e-9, refusal);
    return "contrast";
  }
  const round = /^(light|dark)\.page: must be (?:lighter|darker) than the text$/.exec(refusal);
  if (round) {
    const lightness = (role) => contrastOf(colorOf(document, `${round[1]}.${role}`), "#000000");
    assert.equal(lightness("page") > lightness("text"), round[1] === "dark", refusal);
    return "contrast";
  }
  assert.ok(!shaped, `refused a document that fits the format: ${refusal}`);
  return "shape";
}

// --- Documents -------------------------------------------------------------

const HOSTILE = [
  null,
  true,
  0,
  1,
  30,
  85,
  86,
  40.5,
  -1,
  "",
  "x",
  [],
  {},
  "#fff",
  "#12345g",
  "#123456;",
  "#123456\n",
  "url(x)",
  "\ud800",
  "\u202e",
  "\u00a0",
  "caf\u00e9 \ud83d\udcda",
  "../a.png",
  "a//b.png",
  "a.png",
  ".a.png",
  "a.png\n",
  "square",
  ["serif"],
  ["Inherit", "serif"],
  ["Arial\n", "serif"],
  ["-apple-system", "Gill Sans", "sans-serif"],
  Array(9).fill("serif"),
];

/**
 * A colour near `classic`, which usually stays readable, or now and then any.
 *
 * @param {string} classic - The colour to stay near.
 * @returns {string} A `#rrggbb`, sometimes in capitals.
 */
function color(classic) {
  if (rand() < 0.05) return `#${int(0, 0xffffff).toString(16).padStart(6, "0")}`;
  const bytes = [...Buffer.from(classic.slice(1), "hex")].map((c) =>
    Math.min(255, Math.max(0, c + int(-6, 6))),
  );
  const text = Buffer.from(bytes).toString("hex");
  return `#${rand() < 0.2 ? text.toUpperCase() : text}`;
}

/**
 * A document that mostly fits the format, with now and then one bad value.
 *
 * @returns {Buffer} The file.
 */
function generated() {
  const document = { schemaVersion: 1 };
  const sections = Object.entries(schema.properties);
  for (let n = int(1, 5); n > 0; n -= 1) {
    const [name, rule] = pick(sections);
    const target = rule.$ref ? schema.$defs.mode : rule;
    if (target.enum) document[name] = pick(target.enum);
    if (name === "logos") document.logos = { light: "a.png", alt: pick(["Shelf", "\u2003a"]) };
    if (!target.properties) continue;
    const section = (document[name] ??= {});
    const [key, value] = pick(Object.entries(target.properties));
    if (value.$ref?.endsWith("color")) {
      section[key] = color(CLASSIC_THEME[name][key]);
    } else if (value.$ref) section[key] = pick([["Georgia", "serif"], ["monospace"]]);
    else if (key === "scrimOpacity") section[key] = int(30, 85);
    else if (key === "dark") section[key] = pick(["a.png", "art/b.png"]);
  }
  if (rand() < 0.3) {
    const holder = pick([
      document,
      ...Object.values(document).filter((v) => v?.constructor === Object),
    ]);
    holder[pick([...Object.keys(holder), "constructor", "css"])] = pick(HOSTILE);
  }
  return Buffer.from(JSON.stringify(document));
}

/**
 * A few random edits of a file's bytes.
 *
 * @param {Buffer} bytes - The file.
 * @returns {Buffer} The edited file.
 */
function mutated(bytes) {
  let out = Buffer.from(bytes);
  for (let n = int(1, 3); n > 0; n -= 1) {
    const at = int(0, out.length);
    const piece = Buffer.from(
      rand() < 0.2
        ? [int(0, 255)]
        : pick(['"', "{", "}", ",", ":", "1", ".0", "e0", "\\ud800", "#", " ", "f"]),
    );
    const cut = pick([0, 0, 1, 1, int(1, 6)]);
    out = Buffer.concat([
      out.subarray(0, at),
      rand() < 0.7 ? piece : Buffer.of(),
      out.subarray(at + cut),
    ]);
  }
  return out;
}

// --- Logos -------------------------------------------------------------------

const SIGNATURE = Buffer.from("89504e470d0a1a0a", "hex");
const MALFORMED = "is not a well-formed PNG";
/** Bit depths and colour types PNG defines. */
const DEPTHS = new Set(
  "1/0 2/0 4/0 8/0 16/0 8/2 16/2 1/3 2/3 4/3 8/3 8/4 16/4 8/6 16/6".split(" "),
);
/** Chunks between the header and the end, and the answer each calls for. */
const CHUNKS = [
  ["IDAT", null],
  ["IDAT", null],
  ["PLTE", null],
  ["tEXt", null],
  ["tRNS", null],
  ["acTL", "is animated"],
  ["fcTL", "is animated"],
  ["fdAT", "is animated"],
  ["ABCD", MALFORMED],
  ["IHDR", MALFORMED],
];

/**
 * One PNG chunk.
 *
 * @param {string} kind - Its type.
 * @param {Buffer} data - Its data.
 * @returns {Buffer} The chunk with its length and checksum.
 */
function chunk(kind, data) {
  const body = Buffer.concat([Buffer.from(kind, "latin1"), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), body.length + 4);
  return out;
}

/**
 * A logo from random parts, and the start of the answer they call for.
 *
 * @returns {{ bytes: Buffer, answer: string | null }} The file and the answer; `null` for a good logo.
 */
function assembled() {
  const usual = rand() < 0.6;
  const width = usual ? int(1, 180) : pick([0, 1, 180, 181, 1024, 1025, 2 ** 31]);
  const height = usual ? int(30, 200) : pick([0, 29, 30, 31, 1024, 1025, 2 ** 32 - 1]);
  const [depth, kind] = rand() < 0.8 ? [8, 6] : [pick([0, 1, 2, 4, 8, 16, 32]), int(0, 7)];
  const tail = rand() < 0.8 ? [0, 0, int(0, 1)] : [int(0, 1), int(0, 1), int(0, 2)];
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  Buffer.from([depth, kind, ...tail]).copy(header, 8);
  const parts = [CHUNKS[0], ...Array.from({ length: int(0, 3) }, () => pick(CHUNKS))]
    .slice(rand() < 0.1 ? 1 : 0)
    .sort(() => rand() - 0.5);
  const bytes = Buffer.concat([
    SIGNATURE,
    chunk("IHDR", header),
    ...parts.map(([name]) => chunk(name, Buffer.alloc(int(0, 40), int(0, 255)))),
    chunk("IEND", Buffer.of()),
  ]);
  const known = DEPTHS.has(`${depth}/${kind}`) && !tail[0] && !tail[1] && tail[2] < 2;
  const inside = height >= 30 && height <= 1024 && width >= 1 && width <= 1024;
  const answer = !known
    ? MALFORMED
    : (parts.find(([, problem]) => problem)?.[1] ??
      (parts.some(([name]) => name === "IDAT") ? null : MALFORMED) ??
      (inside && width / height <= 6 ? null : "must be 30 to 1024 pixels high"));
  return { bytes, answer };
}

/**
 * Holds the logo check to one put-together logo; returns how it went.
 *
 * @returns {string} `accepted logo` or `refused logo`.
 */
function checkLogo() {
  const { bytes, answer } = assembled();
  const said = logoProblem(bytes);
  assert.ok(
    answer === null ? said === undefined : said?.startsWith(answer),
    `a logo gave ${said}, not ${answer}: ${bytes.toString("hex")}`,
  );
  if (answer !== null) return "refused logo";
  const changed = Buffer.from(bytes);
  changed[int(0, bytes.length - 1)] ^= int(1, 255);
  const cut = bytes.subarray(0, int(0, bytes.length - 1));
  const longer = Buffer.concat([bytes, Buffer.of(int(0, 255))]);
  for (const other of [changed, cut, longer]) {
    assert.equal(logoProblem(other), MALFORMED, other.toString("hex"));
  }
  return "accepted logo";
}

/**
 * What every accepted logo is, by its raw header.
 *
 * @param {Buffer} bytes - The file.
 */
function replayLogo(bytes) {
  if (logoProblem(bytes) !== undefined) return;
  const [width, height] = [bytes.readUInt32BE(16), bytes.readUInt32BE(20)];
  assert.ok(bytes.length <= 32768 && width <= 1024 && height >= 30 && height <= 1024);
  assert.ok(bytes.subarray(-12).equals(chunk("IEND", Buffer.of())));
}

// --- The run ----------------------------------------------------------------

const corpus = path.join(root, "fuzz/corpus/theme_package");
const seeds = [];
/** The logo every path of a fuzzed document resolves to. */
const logo = fs.readFileSync(
  path.join(root, "examples/plugins-theme-reading-room/assets/logo.png"),
);
for (const name of fs.readdirSync(corpus)) {
  const bytes = fs.readFileSync(path.join(corpus, name));
  if (bytes[0] % 4 === 0) seeds.push(bytes.subarray(1));
  else if (bytes[0] % 4 !== 3) replayLogo(bytes.subarray(1));
}
const cases = path.join(root, "crates/bookclerk-plugin-abi/fixtures/tools/theme-cases.json");
for (const { document, files = {} } of JSON.parse(fs.readFileSync(cases, "utf8")).cases) {
  seeds.push(Buffer.from(document));
  for (const file of Object.values(files)) replayLogo(Buffer.from(file, "base64"));
}

const counts = {};
const run = (bytes) => {
  try {
    const result = checkDocument(bytes);
    counts[result] = (counts[result] ?? 0) + 1;
  } catch (err) {
    console.error(`FAIL theme fuzz (FUZZ_SEED=${process.env.FUZZ_SEED ?? "default"})`);
    console.error(JSON.stringify(bytes.toString("latin1")));
    throw err;
  }
};
for (const seed of seeds) run(seed);
for (let n = 0; n < ITERATIONS; n += 1) {
  const base = rand() < 0.6 ? generated() : pick(seeds);
  run(rand() < 0.4 ? mutated(base) : base);
  const result = checkLogo();
  counts[result] = (counts[result] ?? 0) + 1;
}
for (const outcome of ["accepted", "contrast", "shape", "accepted logo", "refused logo"]) {
  assert.ok(
    counts[outcome] >= ITERATIONS / 100,
    `theme fuzz met too few of: ${outcome} ${JSON.stringify(counts)}`,
  );
}
console.log(`ok theme fuzz against the schema and its own formula (${JSON.stringify(counts)})`);
