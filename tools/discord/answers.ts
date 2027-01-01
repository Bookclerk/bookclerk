// The first answer to an interaction, and what a command works with.

import type { Clubs } from "./clubs.ts";
import type { Env } from "./env.ts";
import { EPHEMERAL, message, type Message } from "./render.ts";
import type { Routing } from "./routing.ts";

/** Discord's interaction response types this bot uses. */
export const RESPONSE = {
  /** A new message. */
  message: 4,
  /** "Thinking", replaced later. */
  deferred: 5,
  /** Acknowledge a private component and edit its message later. */
  deferredUpdate: 6,
  /** Replace the button's message. */
  update: 7,
  /** Suggestions for the option being typed. */
  suggestions: 8,
  /** Collect fresh input without putting it in a button or a URL. */
  modal: 9,
} as const;

/** One suggestion for an option. */
export interface Choice {
  /** What the person sees, at most 100 characters. */
  readonly name: string;
  /** What the command gets, at most 100 characters. */
  readonly value: string;
}

/** The first answer to an interaction. */
export interface FirstAnswer {
  /** Response type. */
  readonly type: number;
  /** The message, the flags of the note, or suggestions. */
  readonly data?:
    | Message
    | {
        readonly custom_id: string;
        readonly title: string;
        readonly components: readonly unknown[];
      }
    | { /** Flag bits. */ readonly flags: number }
    | { /** Suggestions, at most 25. */ readonly choices: readonly Choice[] };
}

/** What a command works with. */
export interface Context {
  /** Bindings. */
  readonly env: Env;
  /** The routing database. */
  readonly routing: Routing;
  /** The same database's club tables. */
  readonly clubs: Clubs;
  /** Keeps work going after the first answer was sent. */
  readonly later: (work: Promise<unknown>) => void;
}

/**
 * Bounds work that has to finish in time to answer Discord. Reject on
 * timeout so a failed link lookup can never be read as "no library".
 *
 * @param work - One read or a group of reads.
 * @param ms - How long to wait, in milliseconds.
 * @returns The result if it arrives in time.
 * @throws When the work fails or takes too long.
 */
export async function inTime<T>(work: Promise<T>, ms: number): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error("No answer in time")), ms);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearTimeout(timer);
  }
}

/** Deferred global reads share 19 seconds, leaving ten seconds to deliver the edit. */
export const GLOBAL_MS = 19_000;

/** Four Discord edit attempts plus three seconds of retry delays fit in ten seconds. */
export const GLOBAL_EDIT_ATTEMPT_MS = 1750;

/**
 * Start a read only if time remains. Charge earlier routing and quota
 * checks to the same budget so a late result cannot start another lookup.
 *
 * @param deadline - Last instant for all reads, Unix milliseconds.
 * @param read - One operation, started only within the deadline.
 * @param cap - Optional shorter limit for this operation, in milliseconds.
 * @returns The result if it arrives in time.
 * @throws When the operation fails or the budget is spent.
 */
export async function before<T>(
  deadline: number,
  read: () => Promise<T>,
  cap = GLOBAL_MS,
): Promise<T> {
  const left = Math.min(cap, deadline - Date.now());
  if (left <= 0) throw new Error("No answer in time");
  return inTime(read(), left);
}

/**
 * A message as the first answer.
 *
 * @param data - The message.
 * @returns The answer.
 */
export function show(data: Message): FirstAnswer {
  return { type: RESPONSE.message, data };
}

/**
 * A private message as the first answer.
 *
 * @param content - Safe text.
 * @returns The answer.
 */
export function say(content: string): FirstAnswer {
  return show(message(content, EPHEMERAL));
}

/**
 * An answer as it is shown where it was asked for. Private answers disappear
 * after a while, which hides them from others in a channel. In a direct
 * message with the bot nobody else reads along, so there they stay.
 *
 * @param direct - Whether it was asked for in a direct message with the bot.
 * @param answer - The answer.
 * @returns The answer to send.
 */
export function kept(direct: boolean, answer: FirstAnswer): FirstAnswer {
  const { data } = answer;
  if (!direct || data === undefined || !("flags" in data)) return answer;
  return { ...answer, data: { ...data, flags: data.flags & ~EPHEMERAL } };
}

/**
 * Replaces the message a button was on.
 *
 * @param content - Safe text.
 * @returns The answer.
 */
export function replace(content: string): FirstAnswer {
  return { type: RESPONSE.update, data: message(content) };
}
