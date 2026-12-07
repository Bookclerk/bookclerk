import { describe, expect, it } from "vitest";
import type { RecordingTrack } from "@/lib/api";
import { notableRecording, recordingKey, recordingLabel, sameRecording } from "@/lib/recording";

const narrated: RecordingTrack = { kind: "narration", abridged: false, language: "en" };
const dramatised: RecordingTrack = { kind: "dramatisation", abridged: false };

describe("recording", () => {
  it("keys a track as the server does", () => {
    expect(recordingKey(narrated)).toBe("narration:full:en");
    expect(recordingKey({ ...dramatised, abridged: true })).toBe("dramatisation:abridged:*");
    expect(recordingKey(undefined)).toBe("");
  });

  it("compares tracks by key", () => {
    expect(sameRecording(narrated, { ...narrated })).toBe(true);
    expect(sameRecording(narrated, dramatised)).toBe(false);
    expect(sameRecording(null, undefined)).toBe(true);
    expect(sameRecording(narrated, null)).toBe(false);
  });

  it("labels a track", () => {
    expect(recordingLabel(dramatised, "en")).toBe("Dramatized");
    expect(recordingLabel({ kind: "narration", abridged: true, language: "de" }, "en")).toBe(
      "Narrated · Abridged · German",
    );
  });

  it("names only a recording that is not a plain narration", () => {
    expect(notableRecording(narrated)).toBeNull();
    expect(notableRecording(undefined)).toBeNull();
    expect(notableRecording(dramatised, "en")).toBe("Dramatized");
    expect(notableRecording({ ...narrated, abridged: true }, "en")).toBe("Narrated · Abridged");
  });
});
