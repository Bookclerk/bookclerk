// Both the Workers tests and the offline visual suite use these same, synthetic messages.
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { COMMANDS } from "../commands.ts";
import { layoutFallback, RADAR, REPAINT, wireMessage } from "../discovery-layout.ts";
import { CLUB_TEXT, EPHEMERAL, message, TEXT } from "../render.ts";
import { radarImage } from "../taste-radar.ts";
import { communitySamples } from "./gallery-community.ts";
import { inputSamples } from "./gallery-inputs.ts";
import { readingSamples } from "./gallery-reading.ts";
import type { Sample } from "./gallery-sample.ts";

/** Single-use names identify screenshots and the response within a screenshot. */
export interface Example {
  readonly id: string;
  readonly command: string;
  readonly private: boolean;
  readonly payload: unknown;
  readonly radar?: string;
}

/** Missing commands, duplicate IDs and misspelled commands must fail even before taking a screenshot. */
export function checkCommands(samples: readonly Sample[]): void {
  const wanted = COMMANDS.map((c) => c.name).sort();
  const covered = new Set(samples.map((s) => s.command));
  covered.delete("announcement");
  assert.deepEqual(
    [...covered].sort(),
    wanted,
    "Add a bot gallery reply for every registered command",
  );
  assert.equal(new Set(samples.map((s) => s.id)).size, samples.length, "Repeated gallery example");
}

/** Keep private charts in memory. No network is needed for a cover, attachment or store link. */
async function serialize({ id, command, private: hidden, reply }: Sample): Promise<Example> {
  const chart = reply[RADAR];
  assert.ok(hidden || !(reply.flags & EPHEMERAL), id + ": unexpected private flag");
  assert.ok(hidden || !chart, id + ": public chart");
  const payload = wireMessage(reply, !!chart);
  assert.deepEqual(payload.allowed_mentions.parse, []);
  if (!chart) return { id, command, private: hidden, payload };
  const bytes = await (await radarImage(chart)).arrayBuffer();
  return {
    id,
    command,
    private: hidden,
    payload,
    radar: "data:image/png;base64," + Buffer.from(bytes).toString("base64"),
  };
}

/** Render every fixture. Only genuinely identical, already pictured status strings are omitted. */
export async function gallery(): Promise<Example[]> {
  const replies = [...(await readingSamples()), ...communitySamples()];
  checkCommands(replies);
  const catalog = replies.find((s) => s.id === "book-catalog");
  const show = replies.find((s) => s.id === "podcasts-indexed");
  assert.ok(catalog && show);
  replies.push(
    {
      id: "series-closest",
      command: "series",
      private: false,
      reply: { ...catalog.reply, content: TEXT.seriesFallback },
    },
    { id: "book-wishlist-saved", command: "book", private: true, reply: message(TEXT.wishSaved) },
    {
      id: "book-wishlist-expired",
      command: "book",
      private: true,
      reply: message(TEXT.wishExpired),
    },
  );
  const samples: Example[] = await Promise.all(replies.map(serialize));
  samples.push(
    {
      id: "podcasts-repaint-text",
      command: "podcasts",
      private: true,
      payload: layoutFallback({ ...show.reply, [REPAINT]: true }),
    },
    ...(await inputSamples()),
  );
  for (const [section, notices] of [
    ["notice", TEXT],
    ["club", CLUB_TEXT],
  ] as const) {
    for (const [key, content] of Object.entries(notices)) {
      if (replies.some(({ reply }) => reply.content === content)) continue;
      const id = section + "-" + key.replace(/[A-Z]/g, (letter) => "-" + letter.toLowerCase());
      samples.push({ id, command: "notice", private: true, payload: message(content) });
    }
  }
  const ids = new Set<string>();
  for (const { id } of samples) {
    assert.match(id, /^[a-z0-9]+(?:-[a-z0-9]+)*$/);
    assert.ok(!ids.has(id), "Duplicate response " + id);
    ids.add(id);
  }
  return samples;
}
