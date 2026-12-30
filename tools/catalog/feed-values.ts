// Values as podcast feeds write them: lines of text, numbers, lengths,
// dates and web addresses (docs/adr/global-catalog.md#feed-checks).
//
// Whoever writes a feed writes these, so each reader answers undefined or
// an empty text for what makes no sense. Sans-IO.

import { isPrivateAddress } from "./podcast-export.ts";

/** Longest web address kept, in characters. */
const MAX_ADDRESS = 2048;

/** Longest episode, in seconds: a thousand hours. */
export const MAX_SECONDS = 3_600_000;

/**
 * Text cut to a length, with no half of a surrogate pair in it.
 *
 * @param text - Untrusted text.
 * @param limit - Most UTF-16 units.
 * @returns The text.
 */
export function cut(text: string, limit: number): string {
  const kept = text.length <= limit ? text : text.slice(0, limit).replace(/[\ud800-\udbff]$/, "");
  return kept.replace(/\p{Cs}/gu, "\ufffd").trim();
}

/**
 * Text as one line.
 *
 * @param raw - Untrusted text.
 * @param limit - Most UTF-16 units.
 * @returns It without control characters, spaces joined, cut to the limit.
 */
export function cleanLine(raw: string | undefined, limit: number): string {
  return cut((raw ?? "").replace(/[\p{Cc}\s]+/gu, " ").trim(), limit);
}

/**
 * A whole number from 1.
 *
 * @param raw - Untrusted text.
 * @returns The number, or undefined when it is none or over nine digits.
 */
export function count(raw: string | undefined): number | undefined {
  const value = /^\s*(\d{1,9})(?:\.0+)?\s*$/.exec(raw ?? "")?.[1];
  return value === undefined || Number(value) === 0 ? undefined : Number(value);
}

/**
 * Whether a flag says yes.
 *
 * @param raw - Untrusted text.
 * @returns True for `yes`, `true` and `explicit`.
 */
export function says(raw: string | undefined): boolean {
  return /^\s*(?:yes|true|explicit)\s*$/i.test(raw ?? "");
}

/**
 * A length as `itunes:duration` writes it.
 *
 * @param raw - Seconds, `MM:SS` or `HH:MM:SS`.
 * @returns Whole seconds, or undefined when it is none of them, zero, or
 *   over a thousand hours.
 */
export function durationSeconds(raw: string | undefined): number | undefined {
  const text = raw?.trim() ?? "";
  if (!/^\d{1,9}(?::\d{1,2}){0,2}(?:\.\d{1,6})?$/.test(text)) return undefined;
  const seconds = Math.round(text.split(":").reduce((sum, part) => sum * 60 + Number(part), 0));
  return seconds > 0 && seconds <= MAX_SECONDS ? seconds : undefined;
}

/**
 * A date as feeds write it.
 *
 * @param raw - An RFC 2822 or ISO 8601 date.
 * @returns Seconds since the Unix epoch, or undefined for one that is no
 *   date or is outside 1990 to 2100.
 */
export function dateSeconds(raw: string | undefined): number | undefined {
  const text = raw?.trim().slice(0, 64) ?? "";
  if (text === "") return undefined;
  const written = Date.parse(text);
  // Some tools write a wrong weekday, or a zone name no parser knows.
  const ms = Number.isNaN(written)
    ? Date.parse(text.replace(/^[^\d]{2,12}/, "").replace(/ [A-Z]{2,5}$/i, " GMT"))
    : written;
  const seconds = Math.floor(ms / 1000);
  return seconds >= 631_152_000 && seconds < 4_102_444_800 ? seconds : undefined;
}

/**
 * A web address a record may show.
 *
 * @param raw - Untrusted text.
 * @returns The http or https address, or undefined when it is none, is over
 *   MAX_ADDRESS characters or looks like one person's.
 */
export function openAddress(raw: string | undefined): string | undefined {
  const url = URL.parse(raw?.trim().slice(0, 2 * MAX_ADDRESS) ?? "");
  if (url === null || !/^https?:$/.test(url.protocol) || isPrivateAddress(url)) return undefined;
  return url.href.length <= MAX_ADDRESS ? url.href : undefined;
}
