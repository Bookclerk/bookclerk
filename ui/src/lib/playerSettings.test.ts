import { describe, expect, it } from "vitest";
import { DEFAULT_PLAYER_SETTINGS, parsePlayerSettings } from "./playerSettings";

describe("parsePlayerSettings", () => {
  it("reads what was stored", () => {
    const stored = { skipSeconds: 15, timeline: "book", goOn: false };
    expect(parsePlayerSettings(JSON.stringify(stored))).toEqual(stored);
  });

  it("takes the default for each part it cannot use", () => {
    for (const text of [null, "", "{", "3", "[]", '{"skipSeconds":7,"timeline":"x","goOn":1}']) {
      expect(parsePlayerSettings(text)).toEqual(DEFAULT_PLAYER_SETTINGS);
    }
    expect(parsePlayerSettings('{"skipSeconds":60}')).toEqual({
      ...DEFAULT_PLAYER_SETTINGS,
      skipSeconds: 60,
    });
  });
});
