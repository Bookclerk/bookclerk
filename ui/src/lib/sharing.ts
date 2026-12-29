/**
 * What the patrons of a library may see of each other: the library's
 * switches and each patron's own.
 *
 * @module
 */
import { parseJson } from "@/lib/api";
import { liveFetch as fetch } from "@/lib/liveFetch";

/** One thing patrons may see of each other. */
export type SharingKind = "places" | "stats" | "reviews";

/** One of them, for the library and for the person asking. */
export interface SharedState {
  /** Whether the library lets patrons see it of each other. */
  library: boolean;
  /** Whether the person shows theirs; absent for the operator, who has none. */
  me?: boolean | null;
}

/** What this server lets patrons share; a kind it does not know is left out. */
export type Sharing = Partial<Record<SharingKind, SharedState>>;

/** A kind with the words of its two switches. */
interface SharingWords {
  /** The kind. */
  kind: SharingKind;
  /** The library's switch: its label and what it does. */
  library: { label: string; detail: string };
  /** The patron's own switch. */
  me: { label: string; detail: string };
}

/** The switches in the order they are listed. */
const SHARING_WORDS: readonly SharingWords[] = [
  {
    kind: "places",
    library: {
      label: "Show each other's place in a book",
      detail:
        "How far each patron is, by chapter number. Off hides everyone's. While it is on, anyone can turn it off for themselves.",
    },
    me: {
      label: "Show my place in books",
      detail:
        "Patrons who started the same book see how far you are, so nobody spoils it. Off hides you from them, and them from you.",
    },
  },
  {
    kind: "stats",
    library: {
      label: "Let patrons see each other on the Stats page",
      detail:
        "What each has listened to, leaderboards and awards. Off leaves each patron their own stats and the library's. While it is on, anyone can turn it off for themselves.",
    },
    me: {
      label: "Show me on the Stats page",
      detail:
        "Your listening, finished books and place on the leaderboards. Off hides you there, and the other patrons from you.",
    },
  },
  {
    kind: "reviews",
    library: {
      label: "Show patrons' reviews to each other",
      detail:
        "Written reviews, under the patron's name on the book's page. Off hides everyone's. While it is on, anyone can turn it off for themselves.",
    },
    me: {
      label: "Show my reviews",
      detail:
        "What you write about a book, under your name on its page. Stars without words stay private. Off hides yours, and other patrons' reviews from you.",
    },
  },
];

/** One switch as a page lists it. */
export interface SharingSwitch {
  /** What it is about. */
  kind: SharingKind;
  /** Its label. */
  label: string;
  /** What it does. */
  detail: string;
  /** Whether it is on. */
  on: boolean;
}

/**
 * The switches a page lists, for the kinds this server knows.
 *
 * @param sharing - What the server answered.
 * @param whose - The library's switches, or the person's own.
 * @returns The switches; none of the person's own for one who has none.
 */
export function sharingSwitches(sharing: Sharing, whose: "library" | "me"): SharingSwitch[] {
  return SHARING_WORDS.flatMap((words) => {
    const state = sharing[words.kind];
    const on = state?.[whose];
    if (!state || typeof on !== "boolean") return [];
    const { label, detail } = words[whose];
    const off = whose === "me" && !state.library;
    return [
      {
        kind: words.kind,
        label,
        detail: off ? `${detail} The library has this turned off for everyone now.` : detail,
        on,
      },
    ];
  });
}

/**
 * Reads what patrons see of each other.
 *
 * @returns The library's switches and the person's own.
 */
export async function getSharing(): Promise<Sharing> {
  return parseJson(await fetch("/api/sharing", { credentials: "include" }));
}

/**
 * Changes one switch, and leaves the others as they are.
 *
 * @param whose - The library's switch, or the person's own.
 * @param kind - What it is about.
 * @param on - What it becomes.
 */
export async function setSharing(
  whose: "library" | "me",
  kind: SharingKind,
  on: boolean,
): Promise<void> {
  await parseJson(
    await fetch(`/api/sharing/${whose}`, {
      method: "PATCH",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ [kind]: on }),
    }),
  );
}
