// Replaces discord.ts only in preview.toml. This module has no transport.
import type { Message } from "./render.ts";

/** Per-request mailboxes keyed by fresh synthetic interaction tokens. */
const boxes = new Map<string, Message[]>();

/**
 * Collects replacements for a single synthetic interaction.
 *
 * @param token - One-use synthetic identifier.
 * @returns The collector and its cleanup.
 */
export function listen(token: string): { messages: Message[]; close: () => void } {
  const messages: Message[] = [];
  boxes.set(token, messages);
  return { messages, close: () => void boxes.delete(token) };
}

/**
 * Captures an edit without sending it anywhere.
 *
 * @param _application - The synthetic application id.
 * @param token - The synthetic interaction id.
 * @param answer - What the bot would show.
 * @returns Success for an active scenario.
 * @throws Error for an unknown mailbox.
 */
export async function editAnswer(
  _application: string,
  token: string,
  answer: Message,
): Promise<"ok"> {
  const messages = boxes.get(token);
  if (messages === undefined) throw new Error("unexpected replay edit");
  messages.push(answer);
  return "ok";
}

/** No posts or Discord reads in a replay. */
function blocked(): never {
  throw new Error("Discord access disabled");
}

/** Replays use indexed episodes only and never contact a third-party directory. */
export async function recentEpisodes(): Promise<never[]> {
  return [];
}

export {
  blocked as announceNomination,
  blocked as privateFollowup,
  blocked as answeredMessage,
  blocked as postMessage,
  blocked as readTally,
  blocked as stillIn,
};
