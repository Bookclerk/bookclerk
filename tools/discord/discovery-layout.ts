// Discord Components V2 is a message-level choice. Render this last, after
// checking the attachments. An edit of a deferred reply sets the flag, the
// initial acknowledgement only carries the privacy flag.
import type { RadarAxis } from "./frames.ts";
import type { ActionRow, ButtonComponent, Embed, MenuComponent, Message } from "./render-parts.ts";
import { message as note, oneLine, plain, SERIES_PAGE } from "./render-parts.ts";

/** Permanent flag on a reply composed of layout components. */
export const V2 = 1 << 15;

/** Book lists carry a display model alongside the legacy fallback. Symbols never go on the wire. */
export const LIST = Symbol("book results");

/** Private detail in a channel without the Embed Links permission. */
export const PANEL = Symbol("detail fallback");

/** Work card fields with optional extended reading. Disclosure is local to the client. */
export const MORE = Symbol("work details");

/** Ephemeral chart input. No axis data belongs in ordinary message JSON. */
export const RADAR = Symbol("private taste comparison");

/** Presentation hints for the HTTP transport only. */
export type Display = Message & {
  readonly [RADAR]?: readonly RadarAxis[];
  readonly [LIST]?: BookPage;
  readonly [PANEL]?: string;
  readonly [MORE]?: readonly { label: string; body: string }[];
};

/** The text for the two sections of a visible result, already escaped. */
export interface Item {
  /** Title and display facts. */
  readonly heading: string;
  /** Optional excerpt, with no repeated heading text. */
  readonly excerpt: string;
  /** The action on this item. */
  readonly action: ButtonComponent;
}

/** Metadata for a series page or a complete recommendation list. */
export interface BookPage {
  /** Series or recommendation heading. */
  readonly title: string;
  /** Ranked books, or up to 25 series members in reading order. */
  readonly menu: MenuComponent;
  /** The visible page of books. */
  readonly rows: readonly Item[];
  /** Zero-based offset in the select. */
  readonly offset: number;
  /** Whether the original command is for the club. */
  readonly club: boolean;
  /** Whether this is a list of suggestions. */
  readonly theme: boolean;
  /** Display series members with their catalog positions and private pages of five. */
  readonly series?: boolean;
}

/** Plain text or trusted escaped Markdown within a result group. */
function text(content: string) {
  return { type: 10 as const, content };
}

/** Native section with either one cover or one button as its accessory. */
function section(
  content: string,
  accessory: ButtonComponent | { type: 11; media: { url: string }; description: string },
) {
  return { type: 9 as const, components: [text(content)], accessory };
}

/** Button for a signed source message. Its id contains neither search nor reader data. */
function button(label: string, custom_id: string): ButtonComponent {
  return { type: 2, style: 2, label, custom_id };
}

/** Compose each heading and excerpt with its own button. Always leave an action, even without artwork. */
function row(item: Item, card: Embed) {
  const image = card.thumbnail?.url;
  if (!image)
    return [section([item.heading, item.excerpt].filter(Boolean).join("\n"), item.action)];
  const lines = item.heading.split("\n");
  const caption = item.excerpt || (lines.length > 1 ? lines.pop() : undefined);
  const top = section(lines.join("\n"), {
    type: 11,
    media: { url: image },
    description: oneLine("Cover · " + card.title, 160),
  });
  return caption
    ? [top, section(caption, item.action)]
    : [top, { type: 1 as const, components: [item.action] }];
}

/** Derive show and episode selections exclusively from the validated, public podcast menu. */
function podcasts(message: Message, cards: readonly Embed[]) {
  const menu = message.components[0]?.components[0];
  if (
    menu?.type !== 3 ||
    menu.custom_id !== "podcast" ||
    menu.options.length < cards.length ||
    !message.content.startsWith("**")
  )
    return undefined;
  const rows = cards.map((card, i) => {
    const [by, ...details] = (card.description ?? "").split("\n");
    return {
      heading: ["**" + card.title + "**", by].filter(Boolean).join("\n"),
      excerpt: details.join("\n"),
      action: button("Details", menu.options[i]!.value),
    };
  });
  return { header: message.content, rows, color: 0x7e_8b_ff, controls: message.components };
}

/** Provide private paging and a single confirmation flow for public nominations. */
function books(page: BookPage) {
  const { offset, menu, rows, club, theme, series } = page;
  const count = menu.options.length;
  const through = String(offset + rows.length);
  const range = rows.length === 1 ? through : String(offset + 1) + "–" + through;
  const actions: ButtonComponent[] = [];
  const step = SERIES_PAGE;
  const prefix = "volumes:";
  if (series && offset > 0) actions.push(button("Previous", prefix + String(offset - step)));
  if (series && offset + rows.length < count)
    actions.push(button("Next", prefix + String(offset + step)));
  if (club) actions.push({ type: 2, style: 1, label: "Nominate…", custom_id: "propose" });
  const controls: ActionRow[] = actions.length ? [{ type: 1, components: actions }] : [];
  controls.push({
    type: 1,
    components: [
      {
        ...menu,
        placeholder: series
          ? "Choose a book for private details"
          : club
            ? "Open a book privately"
            : count === 1
              ? "Open book privately"
              : "Choose a book · " + String(count) + " results",
      },
    ],
  });
  return {
    header:
      (theme || series) && rows.length === count
        ? page.title
        : series
          ? page.title + " · Showing " + range
          : page.title + " · " + range + " of " + String(count),
    rows,
    color: theme ? 0xe2_93_53 : 0x4c_b6_b0,
    controls,
  };
}

/** Keep all selectors and link buttons on a rejected layout without relying on embed permission. */
export function readable(reply: Display): Message {
  let content = reply[PANEL];
  if (!content) {
    // Reserve every title before spending the remaining space on blurbs.
    const cards = reply.embeds ?? [];
    const lines = [reply.content, ...cards.map((card) => "**" + card.title + "**")];
    let free = 2000 - lines.join("\n\n").length;
    for (const [i, card] of cards.entries()) {
      const detail = [card.description, ...facts(card)].filter(Boolean).join("\n");
      if (detail && free > detail.length) {
        lines[i + 1] += "\n" + detail;
        free -= detail.length + 1;
      }
    }
    content = lines.join("\n\n");
  }
  const rows = reply[LIST] ? books(reply[LIST]).controls : reply.components;
  return { ...note(content), components: rows };
}

/** A wrapping label and value per row on clients without rich fields. */
function facts(card: Embed) {
  return (card.fields ?? []).map(({ name, value }) => "**" + name + "** · " + value);
}

/** Single work with a byline, distinct access, metadata and synopsis blocks. */
function panel(reply: Display, card: Embed, compact: string, chart?: ReturnType<typeof gallery>) {
  const image = card.thumbnail?.url;
  const fields = card.fields ?? [];
  const series = fields.find((field) => field.name === "Series");
  const heading = ["## " + card.title, card.description, series ? "-# " + series.value : ""]
    .filter(Boolean)
    .join("\n");
  const about = fields.find((field) => field.name === "About the book");
  const facts = fields
    .filter((field) => field !== series && field !== about)
    .map(({ name, value }) => "**" + name + "** · " + value);
  const synopsis = about ? "**About the book**\n" + about.value : "";
  const divider = { type: 14 as const, spacing: 1, divider: true };
  let free = 3980 - heading.length - reply.content.length - facts.join("").length - synopsis.length;
  const items = (reply[MORE] ?? []).flatMap(({ label, body }) => {
    if (free < label.length + 64) return [];
    free -= label.length;
    const value = body.length <= free ? body : oneLine(body, free).replace(/\\+…$/, "…");
    free -= value.length;
    return [{ label, components: [text(value)] }];
  });
  const title = image
    ? section(heading, {
        type: 11,
        media: { url: image },
        description: oneLine("Cover · " + card.title, 160),
      })
    : text(heading);
  const contents =
    free < 0
      ? [text(compact)]
      : [
          title,
          ...(reply.content ? [divider, text(reply.content)] : []),
          ...(chart ? [chart] : []),
          ...(facts.length ? [divider, ...facts.map(text)] : []),
          ...(synopsis ? [divider, text(synopsis)] : []),
          ...(items.length ? [{ type: 24 as const, items }] : []),
        ];
  return {
    flags: V2,
    allowed_mentions: reply.allowed_mentions,
    components: [
      { type: 17 as const, accent_color: card.color, components: contents },
      ...reply.components,
    ],
  };
}

/** Attach the chart to the private reply, with equivalent text for screen readers. */
function gallery(axes: readonly RadarAxis[]) {
  const labels = axes.map(
    ({ name, share, bookShare }, i) =>
      String(i + 1) +
      ". " +
      name +
      " (" +
      String(share / 10) +
      "%, " +
      String(bookShare / 10) +
      "%)",
  );
  return {
    type: 12 as const,
    items: [
      {
        media: { url: "attachment://taste.png" },
        description:
          "Your taste and this book, as a percentage of the chart radius. " + labels.join(". "),
      },
    ],
  };
}

/**
 * Produce a complete replacement payload. No legacy fields can travel with the V2 flag.
 * Five recommendations cost at most 1 heading, 5 × (1 container + 2 × 3
 * section components), 2 rows and their two controls, exactly 40.
 *
 * @param message - Rendered reply after resolving optional attachments.
 * @param uploaded - Whether the private chart is included in this particular upload.
 * @returns A legacy message or a complete native list.
 */
export function wireMessage(message: Display, uploaded = false) {
  const chart = uploaded && message[RADAR] ? gallery(message[RADAR]) : undefined;
  const cards = message.embeds ?? [];
  if (!cards.length && chart)
    return {
      flags: V2,
      allowed_mentions: message.allowed_mentions,
      components: [
        { type: 17 as const, accent_color: 0x488b83, components: [text(message.content), chart] },
        ...message.components,
      ],
    };
  if (!cards.length) return message;
  if (message[PANEL] || message[MORE])
    return panel(message, cards[0]!, message[PANEL] ?? readable(message).content, chart);
  const page = message[LIST];
  const parts = page ? books(page) : podcasts(message, cards);
  if (
    !parts ||
    !parts.rows.length ||
    parts.rows.length > (page?.theme || page?.series ? 5 : 3) ||
    parts.rows.length > cards.length
  )
    return message;
  const { header, rows, color, controls } = parts;
  // Separate cards do not need dividers and each keeps its own Details button.
  if (page?.series || (page?.theme && rows.length > 3)) {
    // Five fully illustrated cards cost 35 components. A middle page
    // needs five more for Previous, Next and the select. Share the first
    // heading rather than dropping a cover or action at the 40-item cap.
    const share =
      page.series && rows.length === SERIES_PAGE && controls[0]?.components.length === 2;
    return {
      flags: V2,
      allowed_mentions: message.allowed_mentions,
      components: [
        ...(share ? [] : [text(header)]),
        ...rows.map((item, i) => ({
          type: 17 as const,
          accent_color: color,
          components: row(
            share && i === 0 ? { ...item, heading: header + "\n" + item.heading } : item,
            cards[i]!,
          ),
        })),
        ...controls,
      ],
    };
  }
  const panels = rows.flatMap((item, i) => [
    { type: 14 as const, spacing: 1, divider: true },
    ...row(item, cards[i]!),
  ]);
  return {
    flags: V2,
    allowed_mentions: message.allowed_mentions,
    components: [
      { type: 17 as const, accent_color: color, components: [text(header), ...panels] },
      ...controls,
    ],
  };
}

/** Present a title, author, series and formats together, with the description on its own line. */
export function resultItem(
  title: string,
  by: string,
  facts: string,
  formats: string,
  excerpt: string,
  id: string,
): Item {
  const heading = [
    "**" + plain(title, 78) + "**",
    plain(by, 52),
    facts ? "-# " + plain(facts, 64) : "",
    formats ? "-# " + formats : "",
  ]
    .filter(Boolean)
    .join("\n");
  return { heading, excerpt, action: button("Details", id) };
}
