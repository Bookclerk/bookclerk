/** Public podcasts in a single private Discord reply. Selection values carry only catalog IDs. */
import {
  GLOBAL_EDIT_ATTEMPT_MS,
  GLOBAL_MS,
  RESPONSE,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import { podcastCall } from "./catalog.ts";
import { editAnswer } from "./discord.ts";
import type { Origin } from "./interactions.ts";
import { isObject } from "./library-key.ts";
import {
  COLOR,
  EPHEMERAL,
  MAX_CONTENT,
  duration,
  message,
  oneLine,
  plain,
  type ActionRow,
  type MenuComponent,
  type Message,
} from "./render-parts.ts";

/** How many choices fit on the initial shelf and on an episode page. */
const PAGE = 10;
/** The service's public episode id within a show. */
const ID = /^[a-f0-9]{16}$/;
/** Only canonical episode pages on the two supported directories. */
const DIRECT =
  /^https:\/\/(?:open\.spotify\.com\/episode\/[A-Za-z0-9]{22}|podcasts\.apple\.com\/podcast\/id[1-9][0-9]{0,15}\?i=[1-9][0-9]{0,15})$/;
/** Safe fallback without a URL, server details or search text. */
const OFFLINE = "The podcast catalog isn’t available right now. Please try again shortly.";

/** Return a positive whole number within its display range. */
function number(value: unknown, max = 999_999_999_999_999) {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 && value <= max
    ? value
    : undefined;
}

/** Short text for a select label. Strip addresses even if the directory title contained one. */
function text(value: unknown, max = 100) {
  return typeof value === "string"
    ? oneLine(
        value
          .slice(0, max * 3)
          .split(/\s+/u)
          .filter((word) => !/:\/\/|www\.|@|[<>]/iu.test(word))
          .join(" "),
        max,
      )
    : "";
}

/** Date, running time and serial position when supplied. */
function facts(row: Record<string, unknown>) {
  const at = number(row["at"], 9_999_999_999),
    seconds = number(row["seconds"], 9_999_999);
  const season = number(row["season"], 99_999),
    episode = number(row["number"], 999_999);
  return [
    at ? new Date(at * 1000).toISOString().slice(0, 10) : "",
    seconds ? duration(Math.ceil(seconds / 60)) : "",
    season ? "Season " + String(season) : "",
    episode ? "Ep. " + String(episode) : "",
    row["explicit"] === true ? "Explicit" : "",
  ]
    .filter(Boolean)
    .join(" · ");
}

/** Clear old cards and components on error when editing a menu's message. */
function note(content: string): Message {
  return { ...message(content), embeds: [] };
}

/** Never put unvalidated content, ids or service error detail on Discord. */
function failure(reply: unknown) {
  const reason = isObject(reply) && reply["ok"] === false ? reply["reason"] : undefined;
  if (reason === "limited") return note("Please wait a minute before browsing more podcasts.");
  if (reason === "missing")
    return note("That podcast or episode is no longer available. Try /podcasts again.");
  if (reason === "invalid")
    return note("Try /podcasts with a show name or a few words about an episode.");
  return note(OFFLINE);
}

/** One card, or the same choices as text where links cannot be embedded. */
function render(
  origin: Origin,
  title: string,
  lines: readonly string[],
  components: ActionRow[],
): Message {
  const parts: string[] = [];
  const embeds = origin.server?.canPost !== false;
  let left = embeds ? 4096 : MAX_CONTENT - title.length - 2;
  for (const line of lines) {
    if (line.length + 1 > left) break;
    parts.push(line);
    left -= line.length + 1;
  }
  const description = parts.join("\n");
  return embeds
    ? { ...message(""), flags: 0, embeds: [{ title, description, color: COLOR }], components }
    : { ...message(title + "\n" + description), embeds: [], components };
}

/** Make results and menu values in one pass so duplicate ids cannot select the wrong entry. */
function choices(items: unknown[], kind: "show" | "episode", listing?: number) {
  const seen = new Set<string>(),
    lines: string[] = [];
  const options: MenuComponent["options"][number][] = [];
  for (const item of items.slice(0, PAGE)) {
    if (!isObject(item)) continue;
    const show = listing ?? number(item["show"]),
      title = text(item["title"]);
    if (!show || !title) continue;
    const id = item["id"];
    if (kind === "episode" && (typeof id !== "string" || !ID.test(id))) continue;
    const value = kind + ":" + String(show) + (kind === "episode" ? ":" + String(id) : "");
    if (seen.has(value)) continue;
    seen.add(value);
    const order = String(options.length + 1) + ". ";
    const detail =
      kind === "show"
        ? ""
        : [listing ? "" : text(item["podcast"], 55), facts(item)].filter(Boolean).join(" · ");
    lines.push("**" + order + plain(title, 78) + "**" + (detail ? "\n" + plain(detail, 78) : ""));
    options.push({
      value,
      label: oneLine(order + title, 100),
      ...(detail ? { description: oneLine(detail, 100) } : {}),
    });
  }
  const menu: ActionRow = {
    type: 1,
    components: [
      {
        type: 3,
        custom_id: "podcast",
        placeholder: kind === "show" ? "Choose a podcast" : "Choose an episode",
        min_values: 1,
        max_values: 1,
        options,
      },
    ],
  };
  return { lines, menu };
}

/** Display just the requested collection. No book or library fallback. */
export function podcastResults(origin: Origin, kind: "show" | "episode", reply: unknown): Message {
  if (!isObject(reply) || reply["ok"] !== true || !isObject(reply["value"])) return failure(reply);
  const items: unknown = reply["value"][kind === "show" ? "podcasts" : "episodes"];
  if (!Array.isArray(items)) return note(OFFLINE);
  if (!items.length)
    return note(
      kind === "show"
        ? "No matching podcasts. Try another show name or topic."
        : "No matching episodes. Try another topic or guest.",
    );
  const { lines, menu } = choices(items, kind);
  return lines.length
    ? render(origin, kind === "show" ? "Podcasts" : "Podcast episodes", lines, [menu])
    : note(OFFLINE);
}

/** A show, its next page or a single episode. Build links only from public numeric IDs and verified pages. */
export function podcastPage(
  origin: Origin,
  show: number,
  episode: string | undefined,
  after: string | undefined,
  reply: unknown,
): Message {
  if (!isObject(reply) || reply["ok"] !== true || !isObject(reply["value"])) return failure(reply);
  const info = reply["value"],
    name = text(info["title"], 120);
  if (!number(show) || info["show"] !== show || !name) return note(OFFLINE);
  const lines: string[] = [],
    rows: ActionRow[] = [];
  const actions: ActionRow["components"][number][] = [];
  const first = {
    type: 2,
    style: 2,
    label: "Show details",
    custom_id: "show:" + String(show),
  } as const;
  let heading = plain(name, 120);
  if (episode !== undefined) {
    const entry = info["selected"];
    if (!ID.test(episode) || !isObject(entry) || entry["id"] !== episode) return note(OFFLINE);
    const title = text(entry["title"], 120);
    if (!title) return note(OFFLINE);
    lines.push("**" + heading + "**");
    heading = plain(title, 120);
    lines.push(facts(entry), plain(text(entry["notes"], 400), 400));
    actions.push(first);
    const page = entry["page"];
    if (typeof page === "string" && DIRECT.test(page))
      actions.push({ type: 2, style: 5, label: "Open episode", url: page });
  } else {
    const by = text(info["author"]),
      categories = info["categories"];
    const labels = Array.isArray(categories)
      ? categories
          .slice(0, 3)
          .map((c) => text(c, 34))
          .filter(Boolean)
      : [];
    const summary = [
      by,
      ...labels,
      text(info["language"], 16),
      info["explicit"] === true ? "Explicit" : "",
    ]
      .filter(Boolean)
      .join(" · ");
    if (summary) lines.push(plain(summary, 170));
    if (!after) lines.push(plain(text(info["description"], 360), 360));
    const entries = info["episodes"];
    const { lines: episodes, menu } = choices(
      Array.isArray(entries) ? entries : [],
      "episode",
      show,
    );
    if (episodes.length) {
      const total = number(info["total"], 20_000);
      lines.push(
        "\n**" +
          (after ? "Older episodes" : "Episodes") +
          (total ? " · " + String(total) + " indexed" : "") +
          "**",
        ...episodes,
      );
      rows.push(menu);
      const next = info["next"];
      if (
        typeof next === "string" &&
        ID.test(next) &&
        next !== after &&
        menu.components[0]?.type === 3 &&
        menu.components[0].options.at(-1)?.value === "episode:" + String(show) + ":" + next
      )
        actions.push({
          type: 2,
          style: 1,
          label: "Older episodes",
          custom_id: "episodes:" + String(show) + ":" + next,
        });
    } else lines.push("No episodes are indexed for this show yet.");
    if (after) actions.push({ ...first, label: "Newest episodes" });
  }
  actions.push({
    type: 2,
    style: 5,
    label: "Podcast Index",
    url: "https://podcastindex.org/podcast/" + String(show),
  });
  const apple = number(info["apple"]);
  if (apple)
    actions.push({
      type: 2,
      style: 5,
      label: "Apple Podcasts",
      url: "https://podcasts.apple.com/podcast/id" + String(apple),
    });
  rows.push({ type: 1, components: actions });
  return render(origin, heading, lines.filter(Boolean), rows);
}

/** Defer a new private command or update the existing private reply in place. */
function deferred(
  context: Context,
  origin: Origin,
  update: boolean,
  answer: () => Promise<Message>,
): FirstAnswer {
  context.later(
    answer()
      .catch(() => note(OFFLINE))
      .then((data) => editAnswer(origin.application, origin.token, data, GLOBAL_EDIT_ATTEMPT_MS)),
  );
  return update
    ? { type: RESPONSE.deferredUpdate }
    : { type: RESPONSE.deferred, data: { flags: EPHEMERAL } };
}

/** Search only the public catalog after charging the same budget as a ranked book search. */
export function podcastSearch(
  context: Context,
  origin: Origin,
  kind: "show" | "episode",
  query: string,
): FirstAnswer {
  return deferred(context, origin, false, async () => {
    const reply = await podcastCall(
      context,
      origin,
      Date.now() + GLOBAL_MS,
      true,
      async (catalog) => catalog.searchPodcasts?.(query, kind, PAGE),
    );
    return podcastResults(origin, kind, reply);
  });
}

/** Drill into a selected result without sending the original query or requesting a library. */
export function podcastDetail(
  context: Context,
  origin: Origin,
  show: number,
  episode?: string,
  after?: string,
): FirstAnswer {
  return deferred(context, origin, true, async () => {
    const reply = await podcastCall(
      context,
      origin,
      Date.now() + GLOBAL_MS,
      false,
      async (catalog) => catalog.podcast?.(show, episode, after),
    );
    return podcastPage(origin, show, episode, after, reply);
  });
}
