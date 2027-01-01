// Discord wire shapes and formatting shared by private replies and public posts.
// All outside display text passes through plain or oneLine before interpolation.

/** Longest message Discord accepts, in characters. */
export const MAX_CONTENT = 2000;

/** Maximum visible books on a series page, under the message component limit. */
export const SERIES_PAGE = 5;

/** Message flag: only the person who used the command sees it. */
export const EPHEMERAL = 64;

/** Message flag: Discord adds no link previews. */
export const SUPPRESS_EMBEDS = 4;

/** A button under a message. */
export interface ButtonComponent {
  /** Component type: button. */
  readonly type: 2;
  /** 1 primary, 2 secondary, 4 destructive. */
  readonly style: 1 | 2 | 4;
  /** What it says. */
  readonly label: string;
  /** What Discord sends back when it is pressed. */
  readonly custom_id: string;
}

/** A button that opens a page. Discord tells the bot nothing about it. */
export interface LinkComponent {
  /** Component type: button. */
  readonly type: 2;
  /** A link. */
  readonly style: 5;
  /** What it says. */
  readonly label: string;
  /** The page. */
  readonly url: string;
}

/** A menu under a message. */
export interface MenuComponent {
  /** Component type: a menu with fixed entries. */
  readonly type: 3;
  /** What Discord sends back when something was chosen. */
  readonly custom_id: string;
  /** What it says before. */
  readonly placeholder: string;
  /** Fewest entries to choose. */
  readonly min_values: number;
  /** Most entries to choose. */
  readonly max_values: number;
  /** The entries, 1 to 25. */
  readonly options: readonly {
    /** What the entry says, at most 100 characters. */
    readonly label: string;
    /** What it stands for. */
    readonly value: string;
    /** A second line. */
    readonly description?: string;
    /** An optional Unicode emoji beside the label. */
    readonly emoji?: { /** Standard emoji sequence. */ readonly name: string };
  }[];
}

/** A poll, as it is created. */
interface Poll {
  /** What it asks. */
  readonly question: { /** At most 300 characters. */ readonly text: string };
  /** The answers, at most ten. */
  readonly answers: readonly {
    /** What the answer shows. */
    readonly poll_media: { /** At most 55 characters. */ readonly text: string };
  }[];
  /** How long it runs, in hours. */
  readonly duration: number;
  /** Whether a person may choose several. */
  readonly allow_multiselect: boolean;
}

/** One book of a post, as a card beside the text. */
export interface Embed {
  /** Its title, in Discord's Markdown. */
  readonly title: string;
  /** Who wrote and reads it, its series and length. */
  readonly description?: string;
  /** Additional sections for help or private book details. */
  readonly fields?: readonly {
    /** Heading, up to 256 UTF-16 code units. */
    readonly name: string;
    /** Lay short facts out side by side when the client has room. */
    readonly inline?: boolean;
    /** Body, up to 1,024 UTF-16 code units. */
    readonly value: string;
  }[];
  /** Colour of the card's edge. */
  readonly color: number;
  /** Its cover. */
  readonly thumbnail?: { /** Address of the picture. */ readonly url: string };
}

/** A message in Discord's shape. */
export interface Message {
  /** The text, in Discord's Markdown. */
  readonly content: string;
  /** Flag bits. */
  readonly flags: number;
  /** Nobody is ever mentioned. */
  readonly allowed_mentions: { /** Kinds of mention that notify. */ readonly parse: readonly [] };
  /** Cards under the text. */
  readonly embeds?: readonly Embed[];
  /** Buttons, in rows. Empty removes the buttons of an edited message. */
  readonly components: readonly {
    /** Component type: a row. */
    readonly type: 1;
    /** The row's buttons, or its one menu. */
    readonly components: readonly (ButtonComponent | LinkComponent | MenuComponent)[];
  }[];
  /** A poll under the text. Only a new message can have one. */
  readonly poll?: Poll;
}

/**
 * Outside text in one line, for a place where Discord reads no formatting.
 *
 * @param text - Untrusted text.
 * @param max - Longest result, in UTF-16 code units.
 * @returns The text without control characters, cut between characters.
 */
export function oneLine(text: string, max: number): string {
  const line = text.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
  if (line.length <= max) return line;
  let cut = "";
  for (const char of line) {
    if (cut.length + char.length > max - 1) break;
    cut += char;
  }
  return `${cut.trimEnd()}…`;
}

/**
 * Makes outside text safe to put in a message: one line, cut to a length,
 * and with every ASCII punctuation character escaped, so Discord reads none
 * of it as a link, a mention or formatting.
 *
 * @param text - Untrusted text.
 * @param max - Most characters kept, before escaping.
 * @returns Text for a message's content.
 */
export function plain(text: string, max: number): string {
  const line = text.replaceAll(/[\p{Cc}\p{Cf}\p{Cs}\p{Z}]+/gu, " ").trim();
  const chars = [...line];
  const cut = chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : line;
  return cut.replaceAll(/[!-/:-@[-`{-~]/g, String.raw`\$&`);
}

/**
 * A message with fixed text.
 *
 * @param content - Text that is already safe.
 * @param flags - Extra flags.
 * @returns The message.
 */
export function message(content: string, flags = 0): Message {
  return {
    content,
    flags: flags | SUPPRESS_EMBEDS,
    allowed_mentions: { parse: [] },
    components: [],
  };
}

/**
 * A running time in words.
 *
 * @param minutes - Whole minutes, at least one.
 * @returns Such as `11 h 22 min`.
 */
export function duration(minutes: number): string {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return [hours > 0 ? `${String(hours)} h` : "", rest > 0 ? `${String(rest)} min` : ""]
    .filter((part) => part !== "")
    .join(" ");
}

/** Teal accent on the bot's discovery and help cards. */
export const COLOR = 0x4c_b6_b0;

/** One select or up to five buttons under a message. */
export type ActionRow = Message["components"][number];
