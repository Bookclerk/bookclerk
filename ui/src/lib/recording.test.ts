import { describe, expect, it } from "vitest";
import type { RecordingTrack } from "@/lib/api";
import {
  languagesDiffer,
  notableRecording,
  queueEntryKey,
  queueEntryRef,
  recordingKey,
  recordingLabel,
  sameRecording,
  workForms,
  writtenLanguage,
} from "@/lib/recording";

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

  it("names a language as a store writes it", () => {
    expect(writtenLanguage("english", "en")).toBe("English");
    expect(writtenLanguage("de", "en")).toBe("German");
    expect(writtenLanguage("en-US", "en")).toBe("American English");
    expect(writtenLanguage(" ", "en")).toBeNull();
    expect(writtenLanguage(null)).toBeNull();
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
    expect(notableRecording({ ...narrated, language: "de" }, "en", true)).toBe("Narrated · German");
  });

  it("tells when a work's recordings differ by language", () => {
    const en = { kind: "narration", abridged: false, language: "en" } as const;
    const items = [
      { work_id: "w", recording: en },
      { work_id: "w", recording: { ...en, language: "de" } },
      { work_id: "x", recording: en },
    ];
    expect(languagesDiffer(items, "w")).toBe(true);
    expect(languagesDiffer(items, "x")).toBe(false);
    expect(languagesDiffer(items, null)).toBe(false);
  });

  it("names the entry a wish joins by its work and track alone", () => {
    expect(queueEntryRef({ work_id: " w ", recording: null })).toEqual({ work_id: "w" });
    const row = { work_id: "w", recording: { ...narrated, more: 1 }, title: "Emma" };
    expect(queueEntryRef(row)).toEqual({ work_id: "w", recording: narrated });
    expect(queueEntryRef({ work_id: null, recording: narrated })).toBeNull();
  });

  it("keys a queue entry by its work and track, apart from its metadata", () => {
    expect(queueEntryKey({ work_id: "w" })).toBe("w");
    expect(queueEntryKey({ work_id: "w", recording: null })).toBe("w");
    expect(queueEntryKey({ work_id: "w", recording: narrated })).toBe("w#narration:full:en");
    expect(queueEntryKey({ work_id: "w", recording: narrated })).not.toBe(
      queueEntryKey({ work_id: "w", recording: dramatised }),
    );
  });

  it("names the forms of a work on its one card", () => {
    const count = (kind: "narration" | "dramatisation", language: string | null, n = 1) => ({
      recording: { kind, abridged: false, language },
      count: n,
      held: false,
      other_language: language !== null && language !== "en",
    });
    expect(workForms([count("narration", "en")], null, "en")).toBeNull();
    // A reading in no known language is counted with the viewer's.
    expect(workForms([count("narration", "en"), count("narration", null)], null, "en")).toBe(
      "2 narrations",
    );
    expect(
      workForms(
        [
          count("narration", "en", 2),
          count("dramatisation", "en"),
          count("narration", "de"),
          count("narration", "fr"),
        ],
        null,
        "en",
      ),
    ).toBe("2 narrations · Dramatized · Also in French and German");
    expect(workForms([count("dramatisation", "en")], null, "en")).toBe("Dramatized");
    // Under a language's own heading, that language is not named again.
    expect(workForms([count("narration", "de")], "de", "en")).toBeNull();
    expect(workForms([count("narration", "de"), count("narration", "es")], "de", "en")).toBe(
      "Also in Spanish",
    );
  });
});
