/**
 * What the Activity page says about the library's background jobs and
 * plugin deliveries: which part of the page each belongs to, and its words.
 *
 * @module
 */
import type { EventDeliveryInfo, JobInfo } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { NO_PLUGIN_NAMES, namePluginKeys, type PluginNames } from "@/lib/pluginNames";

/** The address parameter that lists the library's own upkeep under Done. */
export const UPKEEP_PARAM = "upkeep";

/**
 * A length of time in the unit a person would say it in.
 *
 * @param ms - The length in milliseconds.
 * @returns Such as `450 ms`, `3.2 s`, `45 s`, `12 min` or `3 h`.
 */
export function duration(ms: number): string {
  if (Math.round(ms) < 1000) return `${Math.round(ms)} ms`;
  const tenths = Math.round(ms / 100) / 10;
  if (tenths < 10) return `${tenths} s`;
  const seconds = Math.round(ms / 1000);
  if (seconds < 90) return `${seconds} s`;
  const minutes = Math.round(seconds / 60);
  return minutes < 90 ? `${minutes} min` : `${Math.round(minutes / 60)} h`;
}

/** What each kind of job does, as its row says it, by the part of the page. */
interface JobWords {
  /** While it waits. */
  waiting: string;
  /** While it runs. */
  running: string;
  /** Once it is done. */
  done: string;
  /** After it failed. */
  failed: string;
}

/**
 * Words for a job about one thing.
 *
 * @param verb - What it does, as an instruction: `Sync listening`.
 * @param doing - What it is doing: `Syncing listening`.
 * @param did - What it did: `Synced listening`.
 * @param noun - What failed: `The listening sync`.
 * @returns The row's words.
 */
function words(verb: string, doing: string, did: string, noun: string): JobWords {
  return { waiting: verb, running: doing, done: did, failed: `${noun} failed` };
}

/** Upkeep the library does for itself: nobody asked for it by name. */
const UPKEEP: Record<string, JobWords> = {
  plugin_scheduled: words(
    "Run a plugin's schedule",
    "Running a plugin's schedule",
    "Ran a plugin's schedule",
    "A plugin's scheduled run",
  ),
  discover_candidates: words(
    "Look for books to suggest",
    "Looking for books to suggest",
    "Looked for books to suggest",
    "The search for suggestions",
  ),
  discover_feed: words(
    "Arrange Discover's shelves",
    "Arranging Discover's shelves",
    "Arranged Discover's shelves",
    "Arranging Discover's shelves",
  ),
  discover_request_queue: words(
    "Rank everyone's wishes",
    "Ranking everyone's wishes",
    "Ranked everyone's wishes",
    "Ranking everyone's wishes",
  ),
  intake_drain: words(
    "Look up new wishes",
    "Looking up new wishes",
    "Looked up new wishes",
    "Looking up new wishes",
  ),
  catalog_fill: words(
    "Fill in series and people",
    "Filling in series and people",
    "Filled in series and people",
    "Filling in series and people",
  ),
  follow_check: words(
    "Check followed series and people",
    "Checking followed series and people",
    "Checked followed series and people",
    "Checking followed series and people",
  ),
  show_refresh: words(
    "Look for new episodes",
    "Looking for new episodes",
    "Looked for new episodes",
    "Looking for new episodes",
  ),
  discover_embed: words(
    "Read what the books are about",
    "Reading what the books are about",
    "Read what the books are about",
    "Reading what the books are about",
  ),
  cache_sweep: words(
    "Clear out old pictures",
    "Clearing out old pictures",
    "Cleared out old pictures",
    "Clearing out old pictures",
  ),
  search_index_rebuild: words(
    "Rebuild the search index",
    "Rebuilding the search index",
    "Rebuilt the search index",
    "Rebuilding the search index",
  ),
  library_index_rebuild: words(
    "Rebuild the library's list",
    "Rebuilding the library's list",
    "Rebuilt the library's list",
    "Rebuilding the library's list",
  ),
  file_probe: words(
    "Inspect stored files",
    "Inspecting stored files",
    "Inspected stored files",
    "Inspecting stored files",
  ),
  file_fingerprint: words(
    "Fingerprint stored audio",
    "Fingerprinting stored audio",
    "Fingerprinted stored audio",
    "Fingerprinting stored audio",
  ),
  transcribe: words(
    "Transcribe stored audio",
    "Transcribing stored audio",
    "Transcribed stored audio",
    "Transcribing stored audio",
  ),
  edition_lookup: words(
    "Match editions to books",
    "Matching editions to books",
    "Matched editions to books",
    "Matching editions to books",
  ),
  edition_match: words(
    "Look up book details",
    "Looking up book details",
    "Looked up book details",
    "Looking up book details",
  ),
  passage_lookup: words(
    "Read plot summaries",
    "Reading plot summaries",
    "Read plot summaries",
    "Reading plot summaries",
  ),
};

/** Work people ask for, besides scans and downloads, which name their target. */
const ASKED: Record<string, JobWords> = {
  listen_sync: words(
    "Sync listening places",
    "Syncing listening places",
    "Synced listening places",
    "The listening sync",
  ),
  plugin_copy: words("Copy a file", "Copying a file", "Copied a file", "Copying a file"),
  ingest_batch: words("Add uploads", "Adding uploads", "Added uploads", "Adding uploads"),
  notify_send: words(
    "Send a notification",
    "Sending a notification",
    "Sent a notification",
    "Sending a notification",
  ),
  invalid: words("Unreadable job", "Unreadable job", "Unreadable job", "An unreadable job"),
};

/**
 * Whether a job is the library's own upkeep, which Done leaves out until
 * asked.
 *
 * @param job - The job.
 * @returns True for upkeep.
 */
export function isUpkeep(job: JobInfo): boolean {
  return Object.hasOwn(UPKEEP, job.kind);
}

/**
 * The name of the book a job is about.
 *
 * @param job - The job.
 * @returns Its title, the id it was asked for by when the library does not
 *   know that id, or `null` for a job about no one book.
 */
function subject(job: JobInfo): string | null {
  if (job.book) return job.book.title;
  return job.title_id ? `a book (${job.title_id})` : null;
}

/**
 * Starts a sentence with a capital.
 *
 * @param text - The sentence.
 * @returns It with its first letter in upper case.
 */
function sentence(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/**
 * The store account a fill keeps to, to follow the books it is about.
 *
 * @param job - The job.
 * @returns Such as ` from the store account kit@example.com`, or empty.
 */
function ofAccount(job: JobInfo): string {
  return job.account ? ` from the store account ${job.account}` : "";
}

/**
 * Words for a download, a companion PDF, a new copy of a book or a copy for
 * the destinations that lack it.
 *
 * @param job - The acquire job.
 * @returns The row's words.
 */
function acquireWords(job: JobInfo): JobWords {
  const book = subject(job);
  if (job.convert) {
    const format = job.convert.split(":")[0]?.toUpperCase();
    const copy = `a copy of ${book ?? "a book"} as ${format}`;
    return words(`Make ${copy}`, `Making ${copy}`, `Made ${copy}`, `Making ${copy}`);
  }
  if (job.copies_only) {
    const books = book ?? `stored books${ofAccount(job)}`;
    const where = "to the destinations missing " + (book ? "it" : "them");
    return words(
      `Copy ${books} ${where}`,
      `Copying ${books} ${where}`,
      `Copied ${books} ${where}`,
      `Copying ${books} ${where}`,
    );
  }
  if (job.pdf_only) {
    const pdf = book ? `the PDF of ${book}` : "every missing PDF";
    return words(
      `Download ${pdf}`,
      `Downloading ${pdf}`,
      `Downloaded ${pdf}`,
      `Downloading ${pdf}`,
    );
  }
  if (!book) {
    return words(
      "Download every waiting book",
      "Downloading every waiting book",
      "Downloaded every waiting book",
      "Downloading every waiting book",
    );
  }
  return {
    waiting: sentence(book),
    running: `Downloading ${book}`,
    done: `Added ${book}`,
    failed: `${sentence(book)} did not download`,
  };
}

/**
 * What the page calls a plugin.
 *
 * @param reference - The plugin's key or id.
 * @param names - The plugins' names.
 * @returns Its name, or the store's when the server gave none.
 */
export function activityPlugin(reference: string, names: PluginNames): string {
  return names.get(reference) ?? storeLabel(reference);
}

/**
 * A job's words for every part of the page.
 *
 * @param job - The job.
 * @param names - The plugins' names.
 * @returns The row's words.
 */
function wordsFor(job: JobInfo, names: PluginNames): JobWords {
  const book = subject(job);
  const plugin = job.plugin ? activityPlugin(job.plugin, names) : null;
  switch (job.kind) {
    case "acquire":
      return acquireWords(job);
    case "scan": {
      const what = job.account ? `the store account ${job.account}` : "the stores";
      return words(
        `Check ${what} for new books`,
        `Checking ${what} for new books`,
        `Checked ${what} for new books`,
        `Checking ${what}`,
      );
    }
    case "integration_scan": {
      const what = plugin ?? "the connected apps";
      return words(
        `Read the books in ${what}`,
        `Reading the books in ${what}`,
        `Read the books in ${what}`,
        `Reading the books in ${what}`,
      );
    }
    case "branch_request": {
      const what = book ?? "a book";
      return words(
        `Ask a branch for ${what}`,
        `Getting ${what} from a branch`,
        `Got ${what} from a branch`,
        `Getting ${what} from a branch`,
      );
    }
    case "chapter_align": {
      const what = book ?? "a book";
      return words(
        `Line up the chapters of ${what}`,
        `Lining up the chapters of ${what}`,
        `Lined up the chapters of ${what}`,
        `Lining up the chapters of ${what}`,
      );
    }
    default:
      return (
        UPKEEP[job.kind] ??
        ASKED[job.kind] ??
        words(job.kind, job.kind, job.kind, `The job ${job.kind}`)
      );
  }
}

/**
 * What an ended download came to. A job can end well although a store
 * refused a book, when the library is set to carry on past such books.
 *
 * @param job - The job.
 * @returns How many books it stored and how many it could not, or `null`
 *   for another kind of job or one that does not say.
 */
function downloaded(job: JobInfo): { stored: number; failed: number } | null {
  if (job.kind !== "acquire" || job.convert || job.copies_only || job.status !== "succeeded") {
    return null;
  }
  const result = job.progress ?? "";
  if (result === "nothing to acquire") return { stored: 0, failed: 0 };
  const count = (name: string) => {
    const found = new RegExp(`\\b${name}=(\\d+)`).exec(result);
    return found ? Number(found[1]) : null;
  };
  const acquired = count("acquired");
  // A copy already in storage is matched instead of downloaded.
  return acquired === null
    ? null
    : { stored: acquired + (count("matched") ?? 0), failed: count("failed") ?? 0 };
}

/**
 * What a fill that ended well came to: how many books it copied.
 *
 * @param job - The job.
 * @returns The row's line, or `null` for another kind of job or one that
 *   does not say.
 */
function filled(job: JobInfo): string | null {
  const found = job.copies_only ? /\bfilled=(\d+)/.exec(job.progress ?? "") : null;
  if (!found) return null;
  const count = Number(found[1]);
  const book = subject(job);
  // Not that nothing is missing: a fill leaves copies whose files were
  // deleted outside Bookclerk as the library's settings left them.
  if (count === 0) {
    return book ? `Found no copy of ${book} to make` : `Found no book to copy${ofAccount(job)}`;
  }
  if (book) return null;
  return count === 1
    ? `Copied 1 book${ofAccount(job)} to the destinations missing it`
    : `Copied ${count} books${ofAccount(job)} to the destinations missing them`;
}

/**
 * A job's own line.
 *
 * @param job - The job.
 * @param names - The plugins' names.
 * @returns Such as `Downloading Dracula`.
 */
export function jobTitle(job: JobInfo, names: PluginNames = NO_PLUGIN_NAMES): string {
  const says = wordsFor(job, names);
  switch (job.status) {
    case "pending":
      return says.waiting;
    case "running":
      return says.running;
    case "failed":
      return says.failed;
    case "cancelled":
      return `Cancelled: ${says.waiting}`;
    default: {
      const came = downloaded(job);
      const copied = filled(job);
      if (copied) return copied;
      if (!came || (came.stored > 0 && came.failed === 0)) return says.done;
      if (came.stored > 0) {
        return `Downloaded ${came.stored} of ${came.stored + came.failed} books`;
      }
      if (came.failed === 0) {
        const book = subject(job);
        return book ? `Nothing to download for ${book}` : "No book was waiting";
      }
      return came.failed > 1 ? `${came.failed} books did not download` : says.failed;
    }
  }
}

/**
 * How far a running job is.
 *
 * @param job - The job.
 * @returns A share from 0 to 1 when its progress counts something
 *   (`3/12 acquiring …`, `12 of 40 titles`, `62%`), else `null`.
 */
export function jobProgress(job: JobInfo): number | null {
  const text = job.progress ?? "";
  const percent = /^(\d{1,3})(?:\.\d+)?%/.exec(text);
  if (percent) return Math.min(1, Number(percent[1]) / 100);
  const counted = /^(\d+)(?:\/| of )(\d+)\b/.exec(text);
  if (!counted || Number(counted[2]) === 0) return null;
  // A download counts the book it is on, which is not finished yet.
  const done = text.includes("/") ? Number(counted[1]) - 1 : Number(counted[1]);
  return Math.min(1, Math.max(0, done / Number(counted[2])));
}

/**
 * Which try a job is on.
 *
 * @param job - The job.
 * @returns `try 2 of 3`, or `null` before the first.
 */
function tries(job: JobInfo): string | null {
  if (!job.attempt_count) return null;
  return job.max_attempts
    ? `try ${job.attempt_count} of ${job.max_attempts}`
    : `try ${job.attempt_count}`;
}

/**
 * A time as a row shows it: the time of day today, else the day too.
 *
 * @param iso - RFC 3339 time.
 * @param now - The current time.
 * @returns The local time, or empty when there is none.
 */
export function rowTime(iso: string | null | undefined, now: Date): string {
  const when = iso ? new Date(iso) : null;
  if (!when || Number.isNaN(when.getTime())) return "";
  if (when.toDateString() === now.toDateString()) {
    return when.toLocaleTimeString(undefined, { timeStyle: "short" });
  }
  return when.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/**
 * The smaller line under a job's own.
 *
 * @param job - The job.
 * @param now - The current time.
 * @param names - The plugins' names.
 * @returns What it is doing, why it failed, or when it ended.
 */
export function jobNote(job: JobInfo, now: Date, names: PluginNames = NO_PLUGIN_NAMES): string {
  const parts: (string | null)[] = [];
  switch (job.status) {
    case "running":
      parts.push(job.progress ?? null, tries(job));
      if (!job.progress) parts.unshift("Started");
      break;
    case "pending":
      // An earlier try's error says why it waits.
      parts.push(job.error ?? null, tries(job) ?? `Asked for ${rowTime(job.created_at, now)}`);
      break;
    case "failed":
      parts.push(
        job.error ?? job.detail ?? "No reason given",
        tries(job),
        rowTime(job.finished_at, now),
      );
      break;
    default:
      parts.push(rowTime(job.finished_at ?? job.created_at, now));
  }
  return namePluginKeys(parts.filter(Boolean).join(" · "), names);
}

/** The jobs of each part of the page, newest first unless said otherwise. */
export interface JobGroups {
  /** Failed for good, can be tried again, and nothing made up for it yet. */
  needsYou: JobInfo[];
  /** Running now. */
  running: JobInfo[];
  /** Waiting for their turn, the next one first. */
  waiting: JobInfo[];
  /** Ended today. */
  today: JobInfo[];
  /** Ended before today. */
  earlier: JobInfo[];
  /** How many ended upkeep jobs are left out of `today` and `earlier`. */
  hiddenUpkeep: number;
}

/**
 * Sorts the library's jobs into the parts of the page.
 *
 * @param jobs - The jobs, newest first.
 * @param now - The current time.
 * @param upkeep - Whether ended upkeep is listed.
 * @returns The jobs of each part.
 */
export function groupJobs(jobs: readonly JobInfo[], now: Date, upkeep: boolean): JobGroups {
  const groups: JobGroups = {
    needsYou: [],
    running: [],
    waiting: [],
    today: [],
    earlier: [],
    hiddenUpkeep: 0,
  };
  for (const job of jobs) {
    if (job.status === "running") groups.running.push(job);
    else if (job.status === "pending") groups.waiting.unshift(job);
    else if (job.retry && !job.superseded) groups.needsYou.push(job);
    // A failure nobody can repeat from here is listed with what ended.
    else if (isUpkeep(job) && !upkeep && (job.status !== "failed" || job.superseded))
      groups.hiddenUpkeep += 1;
    else {
      const ended = new Date(job.finished_at ?? job.created_at ?? 0);
      const today = ended.toDateString() === now.toDateString();
      (today ? groups.today : groups.earlier).push(job);
    }
  }
  return groups;
}

/** What a person can do about a delivery. */
export type DeliveryAction = "retry" | "dismiss" | "resume" | "cancel";

/** Where a delivery stands, in the page's words. */
export type DeliveryState = "stopped" | "paused" | "running" | "waiting";

/**
 * Where a delivery stands.
 *
 * @param row - The delivery.
 * @returns Its state, or `null` once it is done and needs no row.
 */
export function deliveryState(row: EventDeliveryInfo): DeliveryState | null {
  switch (row.state) {
    case "dead_letter":
      return "stopped";
    case "running":
      return "running";
    case "pending":
      return row.hasCheckpoint ? "paused" : "waiting";
    default:
      return null;
  }
}

/** What each state allows, the likeliest first. */
export const DELIVERY_ACTIONS: Record<DeliveryState, readonly DeliveryAction[]> = {
  stopped: ["retry", "dismiss"],
  paused: ["resume", "cancel"],
  running: ["cancel"],
  waiting: ["cancel"],
};

/** The order the states are listed in: what needs someone first. */
const STATE_ORDER: readonly DeliveryState[] = ["stopped", "paused", "running", "waiting"];

/**
 * The deliveries worth a row, the ones that need someone first.
 *
 * @param rows - The deliveries the library reports.
 * @returns Each unfinished one with its state.
 */
export function openDeliveries(
  rows: readonly EventDeliveryInfo[],
): { row: EventDeliveryInfo; state: DeliveryState }[] {
  return rows
    .flatMap((row) => {
      const state = deliveryState(row);
      return state ? [{ row, state }] : [];
    })
    .sort((a, b) => STATE_ORDER.indexOf(a.state) - STATE_ORDER.indexOf(b.state));
}

/**
 * The smaller line under a delivery's plugin.
 *
 * @param row - The delivery.
 * @param state - Where it stands.
 * @param now - The current time.
 * @param names - The plugins' names.
 * @returns Such as `Stopped after 5 tries: the server refused the message`.
 */
export function deliveryNote(
  row: EventDeliveryInfo,
  state: DeliveryState,
  now: Date,
  names: PluginNames = NO_PLUGIN_NAMES,
): string {
  const count = `${row.attemptCount} ${row.attemptCount === 1 ? "try" : "tries"}`;
  const why = row.errorMessage ? `: ${namePluginKeys(row.errorMessage, names)}` : "";
  switch (state) {
    case "stopped":
      return `Stopped after ${count}${why}`;
    case "paused":
      return `Paused part way${why}`;
    case "running":
      return row.cancelRequested ? "Stopping" : `Running, try ${row.attemptCount || 1}`;
    case "waiting":
      return row.attemptCount > 0
        ? `Tries again ${rowTime(row.runAfter, now)}, after ${count}${why}`
        : "Waiting";
  }
}
