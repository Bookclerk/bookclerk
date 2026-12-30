/**
 * What a series or person page shows, as its address holds it, so
 * a reload, a shared link and Back show the same books.
 *
 * @module
 */
import type { SharedLabel, WorkFormat } from "@/lib/api";
import { parseFormat } from "@/lib/formats";

/** Which of a page's shared labels the books are kept to. */
export interface LabelChoice {
  /** Whether it is a genre or a theme. */
  kind: "genre" | "theme";
  /** The genre's id, or the words of a label that has none. */
  value: string;
}

/** The part of a page's state its address holds. */
export interface EntityAddress {
  /** Key of the series' recording tab picked; absent for the usual one. */
  recording?: string;
  /** The format a person's works are kept to; absent for every format. */
  format?: WorkFormat;
  /** The genre or theme the books are kept to; absent for all of them. */
  label?: LabelChoice;
}

/** The address parameters these pages own. */
const PARAMS = ["recording", "format", "genre", "theme"] as const;

/**
 * Reads the page's state from an address.
 *
 * @param search - The address's query, such as `?theme=found%20family`.
 * @returns The state.
 */
export function readEntityAddress(search: string): EntityAddress {
  const params = new URLSearchParams(search);
  const genre = params.get("genre");
  const theme = params.get("theme");
  return {
    recording: params.get("recording") || undefined,
    format: parseFormat(params.get("format")) ?? undefined,
    label: genre
      ? { kind: "genre", value: genre }
      : theme
        ? { kind: "theme", value: theme }
        : undefined,
  };
}

/**
 * Writes the page's state into an address's query, leaving other parts of
 * the app their parameters (`from`, say).
 *
 * @param search - The query now.
 * @param state - The page's state.
 * @returns The new query, with its `?`, or an empty string.
 */
export function writeEntityAddress(search: string, state: EntityAddress): string {
  const params = new URLSearchParams(search);
  for (const name of PARAMS) params.delete(name);
  if (state.recording) params.set("recording", state.recording);
  if (state.format) params.set("format", state.format);
  if (state.label) params.set(state.label.kind, state.label.value);
  const text = params.toString();
  return text ? `?${text}` : "";
}

/**
 * What an address names a label by.
 *
 * @param label - The genre or theme.
 * @returns Its id, or its words when it has none.
 */
export function labelValue(label: SharedLabel): string {
  return label.id ?? label.label;
}
