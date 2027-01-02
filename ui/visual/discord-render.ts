// Static previews of the bot's own wire fixtures. Only text and the generated
// PNG reach the browser. Store links, identity tokens and remote images do not.

/** The renderer deliberately accepts only the component shapes the bot sends. */
type Row = Record<string, unknown>;

/** A new component must get a visual check before it can join the gallery. */
function check(ok: unknown, part: string): asserts ok {
  if (!ok) throw new TypeError("Unsupported Discord " + part);
}

/** Require a JSON object, rejecting arrays and null. */
function row(raw: unknown): Row {
  check(typeof raw === "object" && raw !== null && !Array.isArray(raw), "object");
  return raw as Row;
}

/** Keep wire-format additions from silently disappearing from the snapshots. */
function keys(value: Row, allowed: string): void {
  const names = allowed.split(" ");
  check(
    Object.keys(value).every((key) => names.includes(key)),
    "fields",
  );
}

/** Require a bounded list of components or other records. */
function rows(value: unknown, max: number, min = 1): Row[] {
  check(Array.isArray(value) && value.length >= min && value.length <= max, "list");
  return (value as unknown[]).map(row);
}

/** Require a string, with a bound above the largest text display. */
function string(raw: unknown): string {
  check(typeof raw === "string" && raw.length <= 8192, "text");
  return raw;
}

/** Escape text and attribute values, including every literal part of Markdown. */
function escape(raw: unknown): string {
  return string(raw)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

/** Minimal monochrome glyphs independent of host icon fonts. */
function icon(name: "external" | "down" | "check" | "search"): string {
  const path = {
    external: "M14 4h6v6m0-6L10 14m0-9H6a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-4",
    down: "m5 9 7 7 7-7",
    check: "m4 12 5 5L20 6",
    search: "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6",
  };
  return `<svg aria-hidden="true" class="dc-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="${path[name]}"/></svg>`;
}

/** Render calendar dates in UTC and relative dates against the gallery's fixed clock. */
function timestamp(seconds: number, kind: string): string {
  if (kind === "D")
    return new Date(seconds * 1000).toLocaleDateString("en-US", {
      dateStyle: "long",
      timeZone: "UTC",
    });
  const delta = seconds - Date.UTC(2027, 0, 1, 12) / 1000;
  const units = [
    ["year", 31536000],
    ["month", 2592000],
    ["day", 86400],
    ["hour", 3600],
    ["minute", 60],
    ["second", 1],
  ] as const;
  const [unit, size] = units.find(([, n]) => Math.abs(delta) >= n) ?? units[5];
  return new Intl.RelativeTimeFormat("en-US", { numeric: "auto" }).format(
    Math.trunc(delta / size),
    unit,
  );
}

/** Parse the bot's inline punctuation before escaping. Links have no live destination. */
function inline(line: string): string {
  const tokens =
    /\\([!-/:-@[-`{-~])|\*\*|`|\[([^\]\n]{1,200})\]\(<https:\/\/[^>\s]+>\)|<t:(\d{1,12}):([DR])>/gu;
  let html = "",
    at = 0,
    code = false,
    bold = false;
  for (const match of line.matchAll(tokens)) {
    const [token, literal, label, seconds, kind] = match;
    html += escape(line.slice(at, match.index));
    at = match.index + token.length;
    if (token === "`") {
      html += code ? "</code>" : "<code>";
      code = !code;
    } else if (code) html += escape(token);
    else if (literal) html += escape(literal);
    else if (token === "**") {
      html += bold ? "</strong>" : "<strong>";
      bold = !bold;
    } else if (label) html += `<span class="dc-link">${escape(label)}</span>`;
    else html += `<span class="dc-date">${escape(timestamp(Number(seconds), kind))}</span>`;
  }
  return html + escape(line.slice(at)) + (code ? "</code>" : "") + (bold ? "</strong>" : "");
}

/** Preserve Discord heading, subtext, list and paragraph spacing inside one text display. */
function markdown(value: unknown): string {
  const lines = string(value)
    .split("\n")
    .map((line) => {
      const prefix = /^(### |## |# |-# |- )/u.exec(line)?.[0];
      const style =
        prefix === "-# "
          ? "dc-subtext"
          : prefix === "- "
            ? "dc-bullet"
            : prefix === "### "
              ? "dc-small-title"
              : prefix
                ? "dc-title"
                : "dc-line";
      return `<div class="${style}">${inline(line.slice(prefix?.length ?? 0)) || "<br>"}</div>`;
    });
  return `<div class="dc-text">${lines.join("")}</div>`;
}

/** CSS receives only a validated six-digit hex color. */
function accent(color: unknown): string {
  check(
    typeof color === "number" && Number.isInteger(color) && color >= 0 && color <= 0xffffff,
    "accent",
  );
  return "#" + color.toString(16).padStart(6, "0");
}

/** Stable local illustrations stand in for publisher artwork without revealing the source URL. */
function artwork(media: unknown, description?: unknown): string {
  const src = row(media);
  keys(src, "url");
  const url = string(src.url);
  check(/^(?:https:\/\/|attachment:\/\/cover-)/u.test(url), "thumbnail");
  let seed = 0;
  for (const character of url) seed = (Math.imul(31, seed) + character.charCodeAt(0)) >>> 0;
  const app = url === "https://bookclerk.app/favicon-96x96.png";
  const podcast = !app && typeof description === "string" && description.startsWith("Artwork · ");
  const label = description ?? (app ? "Bookclerk" : "Book cover");
  const signal = [8, 18, 32, 20, 42, 26, 12]
    .map(
      (height, index) =>
        `<rect x="${10 + index * 8}" y="${(64 - height) / 2}" width="4" height="${height}" rx="2"/>`,
    )
    .join("");
  const motif = app
    ? '<path d="M8 15q14-5 24 3 10-8 24-3v35q-14-5-24 3-10-8-24-3z"/><path d="M32 18v35M15 25h11m-11 7h11m12-7h11m-11 7h11" fill="none" stroke="var(--dc-ink)" stroke-width="2"/>'
    : podcast
      ? signal
      : '<circle cx="42" cy="38" r="14"/><path d="M0 58 24 36l24 24 16-10v38H0z" fill="var(--dc-hill)"/><path d="m0 71 14-9 26 3 24-12v35H0z" fill="var(--dc-ink)"/><path d="M11 11h42M18 17h28M20 80h24" stroke="currentColor" stroke-width="2"/>';
  const kind = app || podcast ? "square" : "book";
  return `<svg class="dc-cover dc-${kind} dc-palette-${app ? 0 : seed % 6}" viewBox="0 0 64 ${kind === "square" ? 64 : 88}" role="img" aria-label="${escape(label)}"><rect width="64" height="88" fill="var(--dc-ink)"/><circle cx="8" cy="60" r="54" fill="var(--dc-hill)" opacity=".42"/><g fill="currentColor">${motif}</g></svg>`;
}

/** Legacy embeds can have inline facts as well as full-width text fields. */
function embed(card: Row): string {
  keys(card, "title description fields color thumbnail");
  const image = card.thumbnail ? artwork(card.thumbnail) : "";
  const description = card.description ? markdown(card.description) : "";
  const fields = rows(card.fields ?? [], 25, 0)
    .map((field) => {
      keys(field, "name value inline");
      return `<div class="dc-field${field.inline === true ? " dc-inline" : ""}"><strong>${inline(string(field.name))}</strong>${markdown(field.value)}</div>`;
    })
    .join("");
  return `<div class="dc-card dc-embed" style="--dc-accent:${accent(card.color)}">${image}<div class="dc-small-title">${inline(string(card.title))}</div>${description}<div class="dc-fields">${fields}</div></div>`;
}

/** Simulate Discord buttons without including a destination or a custom interaction ID. */
function button(item: Row): string {
  keys(item, "type style label custom_id url");
  const style = item.style;
  check(style === 1 || style === 2 || style === 4 || style === 5, "button");
  string(style === 5 ? item.url : item.custom_id);
  return `<button class="dc-action dc-style-${style}" type="button" disabled>${escape(item.label)}${style === 5 ? icon("external") : ""}</button>`;
}

/** Open the selector for snapshots so all labels, secondary lines and defaults are checked. */
function menu(item: Row): string {
  keys(item, "type custom_id placeholder options required min_values max_values");
  string(item.custom_id);
  const options = rows(item.options, 25);
  const selected = options.find((option) => option.default === true);
  const label = item.placeholder ?? selected?.label;
  const entries = options
    .map((option) => {
      keys(option, "label description value emoji default");
      string(option.value);
      if (option.emoji !== undefined) keys(row(option.emoji), "name");
      const emoji = option.emoji
        ? `<span aria-hidden="true">${escape(row(option.emoji).name)}</span>`
        : "";
      const hint = option.description ? `<small>${escape(option.description)}</small>` : "";
      const tick = option.default === true ? icon("check") : "";
      return `<li>${emoji}<div>${escape(option.label)}${hint}</div>${tick}</li>`;
    })
    .join("");
  return `<details class="dc-menu" open><summary>${escape(label)}${icon("down")}</summary><ul>${entries}</ul></details>`;
}

/** The only gallery image is the actual PNG generated from the sample taste profile. */
function gallery(item: Row, radar?: string): string {
  keys(item, "type items");
  const [chart] = rows(item.items, 1);
  keys(chart, "media description");
  keys(row(chart.media), "url");
  check(
    row(chart.media).url === "attachment://taste.png" &&
      typeof radar === "string" &&
      radar.length < 2_000_000 &&
      /^data:image\/png;base64,iVBORw0KGgo[A-Za-z0-9+/]+={0,2}$/u.test(radar),
    "radar image",
  );
  return `<img class="dc-radar" alt="${escape(chart.description)}" src="${radar}">`;
}

/** Render Components V2 or classic action rows, validating child types at each level. */
function components(
  value: unknown,
  radar: string | undefined,
  allowed: readonly number[],
  budget = { remaining: 40 },
): string {
  const children = (list: unknown, ...types: number[]) => components(list, radar, types, budget);
  return rows(value, 40)
    .map((item) => {
      check(budget.remaining-- > 0, "component count");
      check(typeof item.type === "number" && allowed.includes(item.type), "component");
      switch (item.type) {
        case 1: {
          keys(item, "type components");
          const controls = rows(item.components, 5);
          check(
            controls.length === 1 || controls.every((control) => control.type === 2),
            "action row",
          );
          return `<div class="dc-actions">${children(controls, 2, 3)}</div>`;
        }
        case 2:
          return button(item);
        case 3:
          return menu(item);
        case 9:
          keys(item, "type components accessory");
          return `<div class="dc-section"><div class="dc-copy">${children(rows(item.components, 3), 10)}</div>${children([item.accessory], 2, 11)}</div>`;
        case 10:
          keys(item, "type content");
          return markdown(item.content);
        case 11:
          keys(item, "type media description");
          return artwork(item.media, item.description);
        case 12:
          return gallery(item, radar);
        case 14:
          keys(item, "type spacing divider");
          return `<hr class="dc-separator${item.divider === false ? " dc-blank" : ""}${item.spacing === 2 ? " dc-large" : ""}">`;
        case 17:
          keys(item, "type components accent_color");
          return `<div class="dc-card" style="--dc-accent:${accent(item.accent_color)}">${children(item.components, 1, 9, 10, 12, 14, 24)}</div>`;
        case 24:
          keys(item, "type items");
          return rows(item.items, 10)
            .map((part) => {
              keys(part, "label description components expanded");
              const hint = part.description ? `<small>${escape(part.description)}</small>` : "";
              return `<details class="dc-disclosure" open><summary><span>${escape(part.label)}${hint}</span>${icon("down")}</summary>${children(part.components, 10)}</details>`;
            })
            .join("");
        default:
          throw new TypeError("Unsupported Discord component");
      }
    })
    .join("");
}

/** Poll choices and duration are visible even when nobody has voted. */
function poll(raw: unknown): string {
  const data = row(raw);
  keys(data, "question answers duration allow_multiselect");
  keys(row(data.question), "text");
  check(data.allow_multiselect === false, "poll type");
  const hours = data.duration;
  check(typeof hours === "number" && Number.isSafeInteger(hours) && hours > 0, "poll duration");
  const duration = hours % 24 ? hours + " hours" : hours === 24 ? "1 day" : hours / 24 + " days";
  const answers = rows(data.answers, 10, 2)
    .map((answer) => {
      keys(answer, "poll_media");
      const media = row(answer.poll_media);
      keys(media, "text");
      return `<li>${escape(media.text)}</li>`;
    })
    .join("");
  return `<div class="dc-card dc-poll"><div class="dc-small-title">${escape(row(data.question).text)}</div><ul>${answers}</ul><div class="dc-subtext">0 votes · ${duration} left</div></div>`;
}

/** Modal text fields and selects are visual samples and cannot be submitted. */
function modal(data: Row): string {
  keys(data, "title custom_id components");
  string(data.custom_id);
  const body = rows(data.components, 5)
    .map((field) => {
      keys(field, "type label description component");
      check(field.type === 18, "modal label");
      const input = row(field.component);
      const label = `<strong>${escape(field.label)}${input.required ? " *" : ""}</strong>`;
      const hint = field.description ? `<small>${escape(field.description)}</small>` : "";
      if (input.type === 3) return `<div>${label}${hint}${menu(input)}</div>`;
      check(input.type === 4 && (input.style === 1 || input.style === 2), "text field");
      keys(input, "type custom_id style required min_length max_length");
      string(input.custom_id);
      const control =
        input.style === 2
          ? '<textarea rows="4" disabled></textarea>'
          : '<input type="text" disabled>';
      return `<label>${label}${hint}${control}</label>`;
    })
    .join("");
  return `<div class="dc-modal"><div class="dc-title">${escape(data.title)}</div>${body}<div class="dc-actions"><button class="dc-action dc-style-2" disabled>Cancel</button><button class="dc-action dc-style-1" disabled>Submit</button></div></div>`;
}

/** Autocomplete labels are public. Their values can contain private selection handles. */
function autocomplete(data: Row): string {
  keys(data, "choices");
  const choices = rows(data.choices, 25, 0).map((choice) => {
    keys(choice, "name value");
    string(choice.value);
    return `<li>${icon("search")}${escape(choice.name)}</li>`;
  });
  return `<ul class="dc-suggestions">${choices.join("") || '<li class="dc-subtext">No matches</li>'}</ul>`;
}

/**
 * Build a static Discord message body from an outgoing message or interaction data.
 *
 * @param payload - The bot's own message, modal or autocomplete fixture.
 * @param radar - Optional local PNG data URI produced by the bot's radar generator.
 * @returns Escaped, offline HTML with disclosures and menus expanded for review.
 * @throws When a payload needs rendering support the gallery does not provide.
 */
export function renderReply(payload: unknown, radar?: string): string {
  const data = row(payload);
  let html = "";
  if ("choices" in data) html = autocomplete(data);
  else if ("custom_id" in data) html = modal(data);
  else {
    keys(data, "content flags allowed_mentions components embeds poll attachments");
    check(data.flags === undefined || Number.isSafeInteger(data.flags), "message flags");
    const layout = typeof data.flags === "number" && (data.flags & 32768) !== 0;
    check(!layout || !("content" in data || "embeds" in data || "poll" in data), "mixed layout");
    if (data.content !== undefined && data.content !== "") html += markdown(data.content);
    html += rows(data.embeds ?? [], 10, 0)
      .map(embed)
      .join("");
    if (data.poll !== undefined) html += poll(data.poll);
    const controls = rows(data.components ?? [], 40, 0);
    if (controls.length)
      html += components(controls, radar, layout ? [1, 9, 10, 12, 14, 17, 24] : [1]);
  }
  check(html.length > 0, "empty reply");
  return `<div class="dc-reply">${html}</div>`;
}
