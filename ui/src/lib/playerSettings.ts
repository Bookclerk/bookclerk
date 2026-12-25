/**
 * How the listener likes the player: kept in this browser, and shared by
 * the small player, the full player and the system's media keys.
 *
 * @module
 */
import { useSyncExternalStore } from "react";
import type { TimelineView } from "@/lib/playerTimeline";

/** The lengths a skip button offers, in seconds. */
export const SKIP_CHOICES = [10, 15, 30, 60] as const;

/** One of {@link SKIP_CHOICES}. */
export type SkipSeconds = (typeof SKIP_CHOICES)[number];

/** What the listener chose. */
export interface PlayerSettings {
  /** How far one press of a skip button moves. */
  skipSeconds: SkipSeconds;
  /** What the timeline covers, in both players. */
  timeline: TimelineView;
  /** Whether the next book in Up next starts when one ends. */
  goOn: boolean;
}

/** What a listener who never chose gets. */
export const DEFAULT_PLAYER_SETTINGS: PlayerSettings = {
  skipSeconds: 30,
  timeline: "chapter",
  goOn: true,
};

/** Where the settings are kept between visits. */
const SETTINGS_KEY = "bookclerk.player.settings";

/**
 * Reads stored settings, taking the default for each part that is missing
 * or not one of the choices.
 *
 * @param text - The stored JSON; `null` when none.
 * @returns The settings.
 */
export function parsePlayerSettings(text: string | null): PlayerSettings {
  let stored: unknown = null;
  try {
    stored = JSON.parse(text ?? "null");
  } catch {
    // Not ours: the defaults stand.
  }
  if (typeof stored !== "object" || stored === null) return DEFAULT_PLAYER_SETTINGS;
  const { skipSeconds, timeline, goOn } = stored as Record<string, unknown>;
  return {
    skipSeconds:
      SKIP_CHOICES.find((choice) => choice === skipSeconds) ?? DEFAULT_PLAYER_SETTINGS.skipSeconds,
    timeline:
      timeline === "book" || timeline === "chapter" ? timeline : DEFAULT_PLAYER_SETTINGS.timeline,
    goOn: typeof goOn === "boolean" ? goOn : DEFAULT_PLAYER_SETTINGS.goOn,
  };
}

/** The settings now; read from storage on first use. */
let current: PlayerSettings | null = null;

/** Who is told when they change. */
const listeners = new Set<() => void>();

/**
 * The listener's settings.
 *
 * @returns The same object until one of them changes.
 */
export function playerSettings(): PlayerSettings {
  if (current) return current;
  let text: string | null = null;
  try {
    text = window.localStorage.getItem(SETTINGS_KEY);
  } catch {
    // Storage is off: the defaults stand.
  }
  current = parsePlayerSettings(text);
  return current;
}

/**
 * Changes some of the settings and remembers them.
 *
 * @param patch - The ones to change.
 */
export function changePlayerSettings(patch: Partial<PlayerSettings>): void {
  current = { ...playerSettings(), ...patch };
  try {
    window.localStorage.setItem(SETTINGS_KEY, JSON.stringify(current));
  } catch {
    // Storage is off: they last for this visit.
  }
  for (const listener of listeners) listener();
}

/**
 * Listens for changed settings.
 *
 * @param listener - Called after each change.
 * @returns Stops listening.
 */
function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/**
 * The listener's settings, re-rendering the caller when they change.
 *
 * @returns The current settings.
 */
export function usePlayerSettings(): PlayerSettings {
  return useSyncExternalStore(subscribe, playerSettings);
}
