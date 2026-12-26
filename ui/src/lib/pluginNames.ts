/**
 * What to call a plugin on the page.
 *
 * The server's records name a plugin by its key, its identity across
 * upgrades: `platform:bookclerk/<package>`, `npm:<registry>#<package>`, or,
 * for one loaded from a folder, that folder's address (`path:file:///…`).
 * Some name one of its instances, by an id. Neither is shown to anyone:
 * whatever may hold one goes through {@link pluginLabel}, or through
 * {@link namePluginKeys} when it is a longer text.
 */

/** Plugins' names by what a record may refer to one by: its key, its id or an instance's id. */
export type PluginNames = ReadonlyMap<string, string>;

/** No names, for a page that has not read them or may not. */
export const NO_PLUGIN_NAMES: PluginNames = new Map();

/** A whole plugin key: its scheme, where it is from, and its package if it has one. */
const PLUGIN_KEY = /^(path|platform|cargo|npm|pypi|registry):([^#]*)(?:#(.*))?$/s;

/** A plugin key inside a longer text: up to a space, a quote or the next key of a list. */
const KEY_IN_TEXT =
  /\b(?:(?:path|cargo|npm|pypi|registry):(?:file|https?):\/\/(?:(?![,;](?:path|platform|cargo|npm|pypi|registry):)[^\s"'`<>\\])+|platform:bookclerk\/[\w.-]+)/g;

/** What cannot follow a whole key: more of its last part. */
const MORE_OF_KEY = /^(?:[\w%/~+@-]|\.\w)/;

/**
 * A text with the keys the server names replaced, wherever they stand.
 *
 * @param text - Any text.
 * @param names - The names the server gave.
 * @returns The text with those keys named.
 */
function nameKnownKeys(text: string, names: PluginNames): string {
  // The longest first, since one key may start another.
  const keys = [...names.keys()]
    .filter((reference) => PLUGIN_KEY.test(reference) && text.includes(reference))
    .sort((a, b) => b.length - a.length);
  return keys.reduce((out, key) => {
    const [first = "", ...rest] = out.split(key);
    return rest.reduce(
      (done, after) => done + (MORE_OF_KEY.test(after) ? key : names.get(key)) + after,
      first,
    );
  }, text);
}

/**
 * A key without the punctuation of the sentence it stands in.
 *
 * @param found - The key and what follows it, up to a space or a quote.
 * @returns The key; a bracket closed at its end is its own if it opens in it.
 */
function trimmedKey(found: string): string {
  let key = found;
  for (;;) {
    const last = key.slice(-1);
    const opened = key.split("(").length >= key.split(")").length;
    if (!/[.:!?\]},;)]/.test(last) || (last === ")" && opened)) return key;
    key = key.slice(0, -1);
  }
}

/**
 * The last part of a path or an address.
 *
 * @param path - The path, with either kind of slash.
 * @returns The part, decoded; empty when there is none.
 */
function lastPart(path: string): string {
  const part = path.replace(/[/\\]+$/, "").split(/[/\\]/);
  const last = part[part.length - 1] ?? "";
  if (!last || last.endsWith(":")) return "";
  try {
    return decodeURIComponent(last);
  } catch {
    // A stray percent sign: shown as it is written.
    return last;
  }
}

/**
 * What a plugin goes by when nothing gives its name: the package its key
 * holds, or the last folder of a path.
 *
 * @param reference - A plugin key, or any other text.
 * @returns The short name; `reference` itself when it is not a plugin key.
 */
export function pluginKeyShortName(reference: string): string {
  const key = PLUGIN_KEY.exec(reference.trim());
  if (!key) return reference;
  return key[3] || lastPart(key[2] ?? "") || "plugin";
}

/**
 * What to call the plugin a record refers to.
 *
 * @param reference - A plugin key, a plugin id or an instance id.
 * @param names - The names the server gave.
 * @returns The plugin's name, or its short name; never a plugin key.
 */
export function pluginLabel(reference: string, names: PluginNames = NO_PLUGIN_NAMES): string {
  return names.get(reference) ?? pluginKeyShortName(reference);
}

/**
 * A text with every plugin key in it replaced by the plugin's name.
 *
 * @param text - Any text, such as a log line or a job's error.
 * @param names - The names the server gave.
 * @returns The text without plugin keys.
 */
export function namePluginKeys(text: string, names: PluginNames = NO_PLUGIN_NAMES): string {
  return (
    names.get(text) ??
    nameKnownKeys(text, names).replace(KEY_IN_TEXT, (found) => {
      const key = trimmedKey(found);
      return pluginLabel(key, names) + found.slice(key.length);
    })
  );
}

/**
 * The references that go by a name, to filter stored records with what the
 * page shows for them.
 *
 * @param typed - What someone typed, in any letter case.
 * @param names - The names the server gave.
 * @param whole - Whether it must be the whole name rather than a part.
 * @returns The keys and ids of the plugins so named.
 */
export function pluginsNamed(typed: string, names: PluginNames, whole: boolean): string[] {
  const wanted = typed.trim().toLowerCase();
  if (!wanted) return [];
  return [...names]
    .filter(([, name]) => {
      const lower = name.toLowerCase();
      return whole ? lower === wanted : lower.includes(wanted);
    })
    .map(([reference]) => reference);
}

/**
 * A folder's name as its address writes it.
 *
 * @param name - The name, or a part of it.
 * @returns The name encoded, as `file:` addresses are on the server.
 */
export function encodedFolder(name: string): string {
  return encodeURI(name)
    .replaceAll("#", "%23")
    .replaceAll("?", "%3F")
    .replaceAll("%5B", "[")
    .replaceAll("%5D", "]");
}

/** How the keys end whose plugins go by one short name. */
export interface ShortNameEndings {
  /** For a key that names a package after a `#`: the whole package. */
  packaged: string;
  /** For a key with no `#`: the last part of its address, as it may be written. */
  folders: string[];
  /** The keys that end so but go by another name. */
  except: string[];
}

/**
 * How a key ends whose plugin goes by a short name, for the keys the server
 * gives no name for: a plugin that was removed, or is only on another node.
 * It finds what {@link pluginKeyShortName} calls by that name.
 *
 * @param typed - The whole short name someone typed, in any letter case; not empty.
 * @param names - The names the server gave.
 * @returns The endings, in lower case.
 */
export function shortNameEndings(typed: string, names: PluginNames): ShortNameEndings {
  const wanted = typed.trim().toLowerCase();
  // An address has its spaces and the like encoded, and its last part no slash.
  const folders = wanted.includes("/")
    ? []
    : [...new Set([`/${wanted}`, `/${encodedFolder(typed.trim()).toLowerCase()}`])];
  const except = [...names]
    .filter(
      ([reference, name]) =>
        name.toLowerCase() !== wanted && pluginKeyShortName(reference).toLowerCase() === wanted,
    )
    .map(([reference]) => reference);
  return { packaged: `#${wanted}`, folders, except };
}

/** What each registry's packages are called. */
const REGISTRY_NAMES: Record<string, string> = {
  cargo: "The Cargo package",
  npm: "The npm package",
  pypi: "The PyPI package",
  registry: "The package",
};

/**
 * Where a plugin came from, in words, for whoever decides what it may do.
 * A folder is named without the path to it.
 *
 * @param key - The plugin's key.
 * @returns A sentence, or `null` for text that is not a plugin key.
 */
export function pluginOrigin(key: string): string | null {
  const [, scheme, source = ""] = PLUGIN_KEY.exec(key.trim()) ?? [];
  if (!scheme) return null;
  const name = pluginKeyShortName(key);
  if (scheme === "path") return `Loaded from the folder “${name}”`;
  if (scheme === "platform") return "Comes with Bookclerk";
  const host = URL.canParse(source) ? new URL(source).host : "";
  return `${REGISTRY_NAMES[scheme]} ${name} from ${host || "an index on the server"}`;
}
