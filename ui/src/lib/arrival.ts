/**
 * Tells the library that the signed-in person opened a page from one of its
 * messages and used it.
 *
 * A link in a message about books carries campaign parameters
 * (`utm_campaign=follow_new_title&…`). They are read once when the app
 * loads, taken out of the address so nobody copies or shares them, and kept
 * in this tab for {@link ARRIVAL_LASTS_MS}, so they survive signing in. The
 * visit is reported only when the person is signed in, still on that page,
 * has looked at it for {@link LOOKED_MS} and has touched, typed or scrolled:
 * a mail scanner or a link preview does none of that. The library checks it
 * against what it sent this person and records it only when they allow it
 * (`docs/adr/link-attribution.md`).
 *
 * @module
 */

import { reportVisit } from "@/lib/api";
import { bookFromPath } from "@/lib/bookRoute";
import { entityFromPath } from "@/lib/routes";

/** What a message's link said about itself, and the page it led to. */
export interface Arrival {
  /** The campaign (`utm_campaign`). */
  campaign: string;
  /** Which run of it (`utm_id`). */
  run: string;
  /** The place in the message (`utm_content`). */
  placement: string;
  /** The path of the page the link led to. */
  path: string;
}

/** An arrival as this tab keeps it. */
interface KeptArrival extends Arrival {
  /** When it arrived, in Unix milliseconds. */
  at: number;
}

/** Where this tab keeps it. */
export const ARRIVAL_KEY = "bookclerk.arrival";

/** How long an arrival waits for its person to sign in, in milliseconds. */
export const ARRIVAL_LASTS_MS = 30 * 60_000;

/** How long the page must have been in view, in milliseconds. */
export const LOOKED_MS = 3_000;

/** How often the time in view is counted, in milliseconds. */
const TICK_MS = 500;

/** The parameters the library writes, all or none. */
const PARAMETERS = ["utm_source", "utm_medium", "utm_campaign", "utm_id", "utm_content"] as const;

/** One part of an attribution, as the library writes it. */
const PART = /^[A-Za-z0-9_.-]{1,128}$/;

/** What shows somebody is using the page. */
const USES = ["pointerdown", "keydown", "wheel", "touchstart"] as const;

/**
 * Reads what an address says about the message it was opened from.
 *
 * @param url - The address.
 * @returns The arrival, or null when the parameters are not the library's
 *   own; and the address without them.
 */
export function readArrival(url: URL): { arrival: Arrival | null; clean: string } {
  const query = url.searchParams;
  const values = PARAMETERS.map((name) => query.getAll(name));
  const [source, medium, campaign, run, placement] = values.map((all) =>
    all.length === 1 ? (all[0] ?? "") : "",
  );
  const ours = source === "bookclerk" && medium === "email";
  if (!ours) return { arrival: null, clean: `${url.pathname}${url.search}${url.hash}` };
  // Cut from the text, so what else is in the query keeps its spelling.
  const kept = url.search
    .slice(1)
    .split("&")
    .filter((pair) => !PARAMETERS.some((name) => pair === name || pair.startsWith(`${name}=`)))
    .join("&");
  const clean = `${url.pathname}${kept ? `?${kept}` : ""}${url.hash}`;
  if (![campaign, run, placement].every((part) => part !== undefined && PART.test(part))) {
    return { arrival: null, clean };
  }
  return {
    arrival: {
      campaign: campaign ?? "",
      run: run ?? "",
      placement: placement ?? "",
      path: url.pathname,
    },
    clean,
  };
}

/**
 * Takes the campaign parameters out of the address as the app loads, and
 * keeps them for this tab. Call it before anything else reads the address.
 */
export function captureArrival(): void {
  const { arrival, clean } = readArrival(new URL(window.location.href));
  const shown = `${window.location.pathname}${window.location.search}${window.location.hash}`;
  if (clean !== shown) window.history.replaceState(window.history.state, "", clean);
  if (!arrival) return;
  try {
    const kept: KeptArrival = { ...arrival, at: Date.now() };
    sessionStorage.setItem(ARRIVAL_KEY, JSON.stringify(kept));
  } catch {
    // Without storage the visit is not reported.
  }
}

/** Forgets the arrival. */
export function forgetArrival(): void {
  try {
    sessionStorage.removeItem(ARRIVAL_KEY);
  } catch {
    // Nothing was kept either.
  }
}

/**
 * The arrival this tab still keeps.
 *
 * @param now - Now, in Unix milliseconds.
 * @returns It, or null when there is none or it is too old, which also
 *   forgets it.
 */
export function keptArrival(now: number): Arrival | null {
  try {
    const text = sessionStorage.getItem(ARRIVAL_KEY);
    if (text === null) return null;
    const { at, campaign, run, placement, path } = JSON.parse(text) as KeptArrival;
    if (typeof at === "number" && now - at >= 0 && now - at < ARRIVAL_LASTS_MS) {
      return { campaign, run, placement, path };
    }
  } catch {
    // Not something this module wrote.
  }
  forgetArrival();
  return null;
}

/**
 * Where to go when the app opens at `/` while an arrival waits: signing in
 * through a provider comes back there, not to the page the message led to.
 *
 * @param url - The address the app opened at.
 * @returns The page's path, or null to stay.
 */
export function arrivalReturn(url: URL): string | null {
  // A sign-in that failed says so at this address.
  if (url.pathname !== "/" || url.search !== "") return null;
  const path = keptArrival(Date.now())?.path;
  return path && (bookFromPath(path) || entityFromPath(path)) ? path : null;
}

/**
 * Waits until the signed-in person has used the page they arrived on, then
 * reports it once. Leaving the page before that forgets it.
 *
 * @returns Stops waiting; the arrival is kept for another try.
 */
export function watchArrival(): () => void {
  const arrival = keptArrival(Date.now());
  if (!arrival) return () => undefined;
  let looked = 0;
  let used = false;
  const onUse = (event: Event) => {
    if (event.isTrusted) used = true;
  };
  const stop = () => {
    window.clearInterval(timer);
    for (const name of USES) window.removeEventListener(name, onUse, true);
  };
  const timer = window.setInterval(() => {
    if (window.location.pathname !== arrival.path) {
      forgetArrival();
      stop();
      return;
    }
    if (document.visibilityState === "visible") looked += TICK_MS;
    if (looked < LOOKED_MS || !used) return;
    forgetArrival();
    stop();
    // A failed report is not tried again: a visit lost is better than a
    // page that keeps asking.
    void reportVisit(arrival).catch(() => undefined);
  }, TICK_MS);
  for (const name of USES) {
    window.addEventListener(name, onUse, { capture: true, passive: true });
  }
  return stop;
}
