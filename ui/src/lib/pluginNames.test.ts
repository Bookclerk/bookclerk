import { describe, expect, it } from "vitest";
import { storeLabel } from "@/lib/catalogTitle";
import {
  namePluginKeys,
  pluginKeyShortName,
  pluginLabel,
  pluginOrigin,
  pluginsNamed,
} from "@/lib/pluginNames";

/** The key of a plugin loaded from a folder, as on the hosted demo. */
const FOLDER = "path:file:///opt/bookclerk/plugins/graphicaudio";

/** The names the server gave. */
const NAMES = new Map([
  [FOLDER, "GraphicAudio"],
  ["graphicaudio", "GraphicAudio"],
  ["6e1d2c3b", "GraphicAudio"],
  ["platform:bookclerk/bookclerk-plugin-database-sqlite", "SQLite"],
]);

describe("pluginLabel", () => {
  it("uses the plugin's name for its key, its id and an instance", () => {
    for (const reference of [FOLDER, "graphicaudio", "6e1d2c3b"]) {
      expect(pluginLabel(reference, NAMES)).toBe("GraphicAudio");
    }
  });

  it.each([
    [FOLDER, "graphicaudio"],
    ["path:file:///home/me/my%20plugins/an%20echo/", "an echo"],
    ["path:file:///srv/50%", "50%"],
    ["path:/srv/libro#libro", "libro"],
    ["path:file:///", "plugin"],
    ["platform:bookclerk/discord-bot", "discord-bot"],
    ["npm:https://registry.npmjs.org/#@me/shop", "@me/shop"],
    ["registry:file:///srv/index.json#me/shop", "me/shop"],
    ["audible", "audible"],
    ["host:discover", "host:discover"],
  ])("names %s without the server's help", (key, name) => {
    expect(pluginKeyShortName(key)).toBe(name);
    expect(pluginLabel(key)).toBe(name);
  });
});

describe("storeLabel", () => {
  it("never shows a plugin key", () => {
    expect(storeLabel(FOLDER)).toBe("GraphicAudio");
    expect(storeLabel("path:file:///opt/plugins/my-shop")).toBe("my-shop");
  });
});

describe("namePluginKeys", () => {
  it("names the keys in a longer text and leaves the rest", () => {
    expect(namePluginKeys(`plugin ${FOLDER}: no answer, see https://a.example/x`, NAMES)).toBe(
      "plugin GraphicAudio: no answer, see https://a.example/x",
    );
    expect(namePluginKeys(`{"bookclerk.plugin":"${FOLDER}","n":1}`, NAMES)).toBe(
      '{"bookclerk.plugin":"GraphicAudio","n":1}',
    );
    expect(namePluginKeys("evt-1:path:file:///opt/plugins/echo")).toBe("evt-1:echo");
    expect(
      namePluginKeys("(platform:bookclerk/bookclerk-plugin-database-sqlite) stopped.", NAMES),
    ).toBe("(SQLite) stopped.");
    expect(namePluginKeys("6e1d2c3b", NAMES)).toBe("GraphicAudio");
  });
});

describe("a key with unusual characters in a longer text", () => {
  it.each([
    ["path:file:///opt/Bookclerk%20(test)/plugins/echo", "echo"],
    ["path:file:///opt/plugins/echo%20(test)", "echo (test)"],
    ["path:file:///opt/a,b;c/echo", "echo"],
  ])("names %s whole", (key, name) => {
    expect(namePluginKeys(`(${key}), again ${key}.`)).toBe(`(${name}), again ${name}.`);
    expect(namePluginKeys(`${key},${key};${key}`)).toBe(`${name},${name};${name}`);
    expect(namePluginKeys(`error: ${key}: gone`, new Map([[key, "Echo"]]))).toBe(
      "error: Echo: gone",
    );
  });

  it("finds a known key with a quote in it, and none inside another key", () => {
    const quoted = "path:file:///opt/Sam's/echo";
    const names = new Map([
      [quoted, "Echo"],
      ["path:file:///opt/plugins/shop", "Shop"],
    ]);
    expect(namePluginKeys(`plugin '${quoted}' stopped`, names)).toBe("plugin 'Echo' stopped");
    expect(namePluginKeys("path:file:///opt/plugins/shop-two stopped", names)).toBe(
      "shop-two stopped",
    );
  });
});

describe("pluginsNamed", () => {
  it("finds every reference a name stands for", () => {
    expect(pluginsNamed(" graphicaudio ", NAMES, true)).toEqual([
      FOLDER,
      "graphicaudio",
      "6e1d2c3b",
    ]);
    expect(pluginsNamed("lite", NAMES, true)).toEqual([]);
    expect(pluginsNamed("lite", NAMES, false)).toHaveLength(1);
    expect(pluginsNamed("  ", NAMES, false)).toEqual([]);
  });
});

describe("pluginOrigin", () => {
  it.each([
    [FOLDER, "Loaded from the folder “graphicaudio”"],
    ["platform:bookclerk/discord-bot", "Comes with Bookclerk"],
    [
      "npm:https://registry.npmjs.org/#@me/shop",
      "The npm package @me/shop from registry.npmjs.org",
    ],
    ["registry:file:///srv/index.json#me/shop", "The package me/shop from an index on the server"],
    ["echo", null],
  ])("says where %s came from", (key, origin) => {
    expect(pluginOrigin(key)).toBe(origin);
  });
});
