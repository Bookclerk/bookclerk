/** Share podcast searches in servers and keep each reader's navigation private. Selection values carry only public directory IDs. */
import {
  GLOBAL_EDIT_ATTEMPT_MS,
  GLOBAL_MS,
  RESPONSE,
  type Context,
  type FirstAnswer,
} from "./answers.ts";
import { recentEpisodes } from "./apple-episodes.ts";
import { podcastCall } from "./catalog.ts";
import { PANEL } from "./discovery-layout.ts";
import { editAnswer } from "./discord.ts";
import type { Origin } from "./interactions.ts";
import { isObject } from "./library-key.ts";
import { podcastThumbnail } from "./podcast-cover.ts";
import {
  type Embed,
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
/** Keep search messages short on mobile. All ten ranked hits remain in the menu. */
const VISIBLE = 3;
/** Indigo distinguishes podcast cards from the book catalog. */
const COLOR = 0x818cf8;
/** Start a fresh query without retaining the last one in a component or database. */
const SEARCH = { type: 2, style: 2, label: "New search", custom_id: "form:podcasts" } as const;
/** English language names for the two- or three-letter codes in the public catalog. */
const LANGUAGES = new Intl.DisplayNames("en", { type: "language", fallback: "none" });
/** Dates in the catalog are calendar days in UTC, never playback offsets. */
const DATES = new Intl.DateTimeFormat("en-US", {
  month: "short",
  day: "numeric",
  year: "numeric",
  timeZone: "UTC",
});
/** The service's public episode id within a show. */
const ID = /^[a-f0-9]{16}$/;
/** Directory episode keys never overlap catalog hashes or page cursors. */
const APPLE = /^a-[1-9][0-9]{0,14}$/;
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

/** Prefer whole sentences and words. Episode notes in the supplement can end midword at 180 characters. */
function synopsis(value: unknown, max: number, episode = false) {
  let line = text(value, 500);
  if (/[➔→➡↗]$/u.test(line)) {
    const split = Math.max(line.lastIndexOf("."), line.lastIndexOf("!"), line.lastIndexOf("。"));
    line = split >= 0 ? line.slice(0, split + 1) : line.slice(0, -1);
  }
  line = line
    .replaceAll(/([.!?])([¿¡])/gu, "$1 $2")
    .replaceAll(/([a-z]{3}[.!?])(?=[A-Z][a-z])/gu, "$1 ");
  const partial = episode && [...line].length >= 179 && !/[.!?。！？…]$/u.test(line);
  if (line.length > max || partial) {
    const cut = oneLine(line, max).replace(/…$/u, "");
    const boundary = cut.match(/^.*[.!?。！？](?:\s|$)/u)?.[0]?.trimEnd();
    if (boundary && boundary.length >= Math.min(65, max / 2)) line = boundary;
    else {
      const space = cut.lastIndexOf(" ");
      line = (space > cut.length / 2 ? cut.slice(0, space) : cut) + "…";
    }
  }
  return plain(line, max);
}

/** Form a compact byline from validated category names and language, omitting unknown codes. */
function tags(info: Record<string, unknown>, max: number) {
  const categories = info["categories"];
  const labels = Array.isArray(categories)
    ? categories
        .slice(0, max)
        .map((value) => text(value, 34))
        .filter(Boolean)
        .map((value) => value.slice(0, 1).toUpperCase() + value.slice(1))
    : [];
  const language = info["language"];
  const name =
    typeof language === "string" && /^[a-z]{2,3}$/i.test(language)
      ? LANGUAGES.of(language)
      : undefined;
  return [...new Set(labels), name, info["explicit"] === true ? "Explicit" : ""]
    .filter(Boolean)
    .join(" · ");
}

/** Date, running time and serial position when supplied. */
function facts(row: Record<string, unknown>) {
  const at = number(row["at"], 9_999_999_999),
    seconds = number(row["seconds"], 9_999_999);
  const season = number(row["season"], 99_999),
    episode = number(row["number"], 999_999);
  return [
    at ? DATES.format(at * 1000) : "",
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

/** One card, with native image support and a text fallback where embeds are unavailable. */
function render(
  origin: Origin,
  title: string,
  lines: readonly string[],
  components: ActionRow[],
  image: ReturnType<typeof podcastThumbnail>,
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
  const content = title + "\n" + description;
  if (!embeds && !image.thumbnail) return { ...message(content), embeds: [], components };
  return {
    ...message(""),
    flags: 0,
    embeds: [{ title, description, color: COLOR, ...image }],
    components,
    ...(embeds ? {} : { [PANEL]: content }),
  };
}

/** A nested episode normally inherits the show. Reject a conflicting explicit show id. */
function matchesEpisode(
  entry: unknown,
  show: number,
  id: unknown,
): entry is Record<string, unknown> {
  return (
    typeof id === "string" &&
    isObject(entry) &&
    entry["id"] === id &&
    (entry["show"] === undefined || entry["show"] === show)
  );
}

/** Make results and menu values in one pass so duplicate ids cannot select the wrong entry. */
function choices(
  items: unknown[],
  kind: "show" | "episode",
  listing?: number,
  previews?: unknown,
  directory = false,
) {
  const cards: Embed[] = [];
  const listings = Array.isArray(previews) ? previews.slice(0, VISIBLE).filter(isObject) : [];
  const seen = new Set<string>(),
    lines: string[] = [];
  const options: MenuComponent["options"][number][] = [];
  for (const item of items.slice(0, PAGE)) {
    if (!isObject(item)) continue;
    const show = listing ?? number(item["show"]),
      title = text(item["title"]);
    if (!show || !title) continue;
    const id = item["id"];
    if (kind === "episode" && (typeof id !== "string" || !(directory ? APPLE : ID).test(id)))
      continue;
    const value = kind + ":" + String(show) + (kind === "episode" ? ":" + String(id) : "");
    if (seen.has(value)) continue;
    seen.add(value);
    const order = String(options.length + 1) + ". ";
    const info =
      listings.find((row) => row["show"] === show && matchesEpisode(row["selected"], show, id)) ??
      listings.find((row) => row["show"] === show) ??
      {};
    const selected = info["selected"];
    const entry = matchesEpisode(selected, show, id) ? selected : item;
    const by =
      kind === "show" ? text(info["author"], 70) : listing ? "" : text(item["podcast"], 70);
    const meta = kind === "show" ? tags(info, 1) : facts(entry);
    const detail = [by, meta].filter(Boolean).join(" · ");
    if (listing) {
      lines.push("**" + order + plain(title, 78) + "**" + (detail ? "\n" + plain(detail, 78) : ""));
    } else if (cards.length < VISIBLE) {
      const description = [
        plain(by, 70),
        plain(meta, 90),
        synopsis(kind === "show" ? info["description"] : entry["notes"], 130, kind === "episode"),
      ]
        .filter(Boolean)
        .join("\n");
      cards.push({
        title: plain(title, 100),
        ...(description ? { description } : {}),
        color: COLOR,
        ...(kind === "episode"
          ? podcastThumbnail(entry["cover"], item["cover"], info["cover"])
          : podcastThumbnail(info["cover"], item["cover"])),
      });
    }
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
        placeholder: kind === "show" ? "Choose a show" : "Choose an episode",
        min_values: 1,
        max_values: 1,
        options,
      },
    ],
  };
  return { lines, cards, menu, count: options.length };
}

/** Display just the requested collection. No book or library fallback. */
export function podcastResults(
  _origin: Origin,
  kind: "show" | "episode",
  reply: unknown,
  query = "",
): Message {
  if (!isObject(reply) || reply["ok"] !== true || !isObject(reply["value"])) return failure(reply);
  const items: unknown = reply["value"][kind === "show" ? "podcasts" : "episodes"];
  if (!Array.isArray(items)) return note(OFFLINE);
  if (!items.length)
    return note(
      kind === "show"
        ? "No matching podcasts. Try another show name or topic."
        : "No matching episodes. Try another topic or guest.",
    );
  const { cards, menu, count } = choices(items, kind, undefined, reply["value"]["previews"]);
  if (!cards.length) return note(OFFLINE);
  const collection = kind === "show" ? "Podcast shows" : "Podcast episodes";
  const heading = plain(text(query, 100), 100);
  const title = "**" + (heading || collection) + "**";
  const caption =
    (heading ? collection + " · " : "") +
    (count > VISIBLE
      ? "Top 3 of " + String(count) + " · See all in the menu"
      : String(count) + (count === 1 ? " result" : " results"));
  return {
    ...message(title + "\n-# " + caption),
    flags: 0,
    embeds: cards,
    components: [menu, { type: 1, components: [SEARCH] }],
  };
}

/** A show, its next page or a single episode. Build links only from public numeric IDs and verified pages. */
export function podcastPage(
  origin: Origin,
  show: number,
  episode: string | undefined,
  after: string | undefined,
  reply: unknown,
  recent: Awaited<ReturnType<typeof recentEpisodes>> = [],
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
    style: 1,
    label: "View show",
    custom_id: "show:" + String(show),
  } as const;
  let heading = plain(name, 120);
  let episodeCover: unknown;
  if (episode !== undefined) {
    const directory = APPLE.test(episode);
    const entry = directory ? recent.find((item) => item.id === episode) : info["selected"];
    if (directory && !entry)
      return {
        ...note("I couldn’t load that episode. Refresh the show and try again."),
        components: [{ type: 1, components: [first] }],
      };
    if (!(directory || ID.test(episode)) || !matchesEpisode(entry, show, episode))
      return note(OFFLINE);
    // The optional directory fallback supplies text only, never artwork.
    if (!directory) episodeCover = entry["cover"];
    const title = text(entry["title"], 120);
    if (!title) return note(OFFLINE);
    lines.push("**" + heading + "**");
    heading = plain(title, 120);
    lines.push(plain(facts(entry), 120));
    const about = synopsis(entry["notes"], 400, true);
    if (about) lines.push("\n**About this episode**", about);
    actions.push(first);
    const page = entry["page"];
    if (typeof page === "string" && DIRECT.test(page))
      actions.push({ type: 2, style: 5, label: "Open episode", url: page });
  } else {
    const by = text(info["author"]);
    lines.push(plain(by, 100), plain(tags(info, 1), 160));
    const about = synopsis(info["description"], 360);
    if (!after && about) lines.push("\n**About this show**", about);
    const entries = recent.length ? recent : info["episodes"];
    const { lines: episodes, menu } = choices(
      Array.isArray(entries) ? entries : [],
      "episode",
      show,
      undefined,
      recent.length > 0,
    );
    if (episodes.length) {
      const total = number(info["total"], 20_000);
      lines.push(
        "\n**" +
          (after ? "Older episodes" : "Latest episodes") +
          (recent.length ? " · Apple Podcasts" : total ? " · " + String(total) + " indexed" : "") +
          "**",
        ...episodes.slice(0, after ? PAGE : VISIBLE),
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
    } else {
      const where = number(info["apple"]) ? "Apple Podcasts" : "Podcast Index";
      lines.push(
        "\n**Listen to episodes**",
        "Browse this show on " + where + ". Bookclerk hasn’t indexed its episodes yet.",
      );
    }
    if (after) actions.push({ ...first, label: "Newest episodes" });
  }
  const apple = number(info["apple"]);
  if (apple)
    actions.push({
      type: 2,
      style: 5,
      label: "Apple Podcasts",
      url: "https://podcasts.apple.com/podcast/id" + String(apple),
    });
  else
    actions.push({
      type: 2,
      style: 5,
      label: "Podcast Index",
      url: "https://podcastindex.org/podcast/" + String(show),
    });
  rows.push({ type: 1, components: actions }, { type: 1, components: [SEARCH] });
  return render(
    origin,
    heading,
    lines.filter(Boolean),
    rows,
    podcastThumbnail(episodeCover, info["cover"]),
  );
}

/** Only an initial server search is shared. Details always open or update a private reply. */
function deferred(
  context: Context,
  origin: Origin,
  mode: "search" | "private" | "update",
  answer: () => Promise<Message>,
): FirstAnswer {
  context.later(
    answer()
      .catch(() => note(OFFLINE))
      .then((data) => editAnswer(origin.application, origin.token, data, GLOBAL_EDIT_ATTEMPT_MS)),
  );
  if (mode === "update") return { type: RESPONSE.deferredUpdate };
  const flags = mode === "search" ? 0 : EPHEMERAL;
  return { type: RESPONSE.deferred, data: { flags } };
}

/** Search only the public catalog after charging the same budget as a ranked book search. */
export function podcastSearch(
  context: Context,
  origin: Origin,
  kind: "show" | "episode",
  query: string,
  hidden = false,
): FirstAnswer {
  return deferred(context, origin, hidden ? "private" : "search", async () => {
    const reply = await podcastCall(
      context,
      origin,
      Date.now() + GLOBAL_MS,
      true,
      async (catalog) => catalog.searchPodcasts?.(query, kind, PAGE),
    );
    return podcastResults(origin, kind, reply, query);
  });
}

/** Drill into a selected result without sending the original query or requesting a library. */
export function podcastDetail(
  context: Context,
  origin: Origin,
  show: number,
  episode?: string,
  after?: string,
  fresh = false,
): FirstAnswer {
  return deferred(context, origin, fresh ? "private" : "update", async () => {
    const directory = episode !== undefined && APPLE.test(episode);
    const deadline = Date.now() + GLOBAL_MS;
    const reply = await podcastCall(context, origin, deadline, false, async (catalog) =>
      catalog.podcast?.(show, directory ? undefined : episode, after),
    );
    // Resolve the Apple show number anew from the catalog. A selection may
    // only choose among that show's recent rows. Never fetch a feed URL.
    if (
      !after &&
      (!episode || directory) &&
      isObject(reply) &&
      reply["ok"] === true &&
      isObject(reply["value"]) &&
      reply["value"]["show"] === show &&
      Date.now() + 2100 < deadline
    ) {
      const info = reply["value"];
      const apple = number(info["apple"]);
      const items = info["episodes"];
      if (apple && (directory || items === undefined || (Array.isArray(items) && !items.length)))
        return podcastPage(origin, show, episode, after, reply, await recentEpisodes(apple));
    }
    return podcastPage(origin, show, episode, after, reply);
  });
}
