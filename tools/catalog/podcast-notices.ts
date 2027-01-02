// Keeps what hubs say until the next hourly run reads it
// (docs/adr/global-catalog.md#hubs).
//
// Hubs call at any time and the feeds are checked once an hour. One Durable
// Object, named `notices`, holds at most two rows a show in between: that
// its feed changed, and until when its hub calls. So a hub that calls
// without end fills nothing.

import { DurableObject } from "cloudflare:workers";
import { keepMenu, type PodcastArtwork } from "./podcast-artwork.ts";
import { podcastWebsite } from "./podcast-links.ts";

/** Result of a refresh claim on a separate artwork partition. */
interface ArtworkClaim {
  /** Only the claimant may complete this update. */
  readonly ticket?: string;
  /** Reusable public covers and any recent public episode details. */
  readonly art?: PodcastArtwork;
}

/** An episode menu can change much sooner than channel artwork. */
const FRESH_MS = 30 * 60_000;
/** Back off failures and bound simultaneous reads across isolates. */
const LEASE_MS = 10 * 60_000;
/** How long to reuse a static cover without reading the feed again. */
const IMAGE_MS = 7 * 86_400_000;
/** Preserve a last good menu for failed refreshes and clicks from an earlier page. */
const KEEP_MS = 24 * 60 * 60_000;

/** A completed on-demand listing, with a fixed stale fallback deadline. */
interface Listing {
  /** Stop offering this listing after this Unix time in milliseconds. */
  readonly expires: number;
  /** Only the approved public text and episode projection. */
  readonly details: Omit<PodcastArtwork, "episodes" | "cover">;
}

/** At most two complete menus per show, never a growing episode archive. */
interface MenuCache {
  /** The most recent successful read. */
  readonly current: Listing;
  /** A displaced page a user could still be choosing from. */
  readonly previous?: Listing;
}

/** Keep a failed or truncated read from extending old menu entries indefinitely. */
function retained(json: string | null | undefined, now: number): MenuCache | undefined {
  if (!json) return undefined;
  const cached = JSON.parse(json) as MenuCache;
  if (cached.current.expires <= now) return undefined;
  return cached.previous && cached.previous.expires > now ? cached : { current: cached.current };
}

/** Resolve an old cursor locally, preserving its following rows when the new prefix is shorter. */
function menuFor(cache: MenuCache, selection?: string) {
  const { current, previous } = cache;
  if (selection && previous) {
    const following = ({ details }: Listing) => {
      const rows = details.recent ?? [];
      const index = rows.findIndex(({ id }) => id === selection);
      return index === -1 ? -1 : rows.length - index - 1;
    };
    if (following(previous) > following(current)) return previous.details;
  }
  return current.details;
}

/** How long a show's hub calls. */
export interface HubLease {
  /** The show's Podcast Index number. */
  readonly show: number;
  /** Until when, seconds since the Unix epoch; 0 when it refused. */
  readonly until: number;
}

/** What hubs said since the last run. */
export interface HubNotices {
  /** Where to go on from next time. */
  readonly last: number;
  /** Podcast Index numbers of the shows whose feed changed. */
  readonly changed: readonly number[];
  /** How long hubs said they call. */
  readonly leases: readonly HubLease[];
}

/** Holds hubs' calls; a later one about the same show replaces the earlier. */
export class PodcastNotices extends DurableObject {
  /**
   * Makes the table when there is none.
   *
   * @param ctx - The object's state.
   * @param env - The bindings, which it does not use.
   */
  constructor(ctx: DurableObjectState, env: unknown) {
    super(ctx, env as never);
    // AUTOINCREMENT never gives a number twice, also after every row is gone.
    ctx.storage.sql.exec(
      `CREATE TABLE IF NOT EXISTS notices (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        show INTEGER NOT NULL,
        lease INTEGER NOT NULL,
        until INTEGER NOT NULL,
        UNIQUE (show, lease)
      )`,
    );
    // The "artwork-<part>" overlays are independent of the live cursor and
    // read-only releases. Existing image rows keep their original lifetime.
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS artwork (
      show INTEGER PRIMARY KEY,
      digest TEXT NOT NULL,
      until INTEGER NOT NULL,
      ticket TEXT,
      art TEXT
    )`);
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS feed_overlay (
      show INTEGER PRIMARY KEY,
      digest TEXT NOT NULL,
      until INTEGER NOT NULL,
      ticket TEXT,
      details TEXT
    )`);
  }

  /** Reuse the selected feed's public facts or grant one caller a refresh lease. */
  async claimArtwork(
    show: number,
    digest: string,
    recent = false,
    selection?: string,
  ): Promise<ArtworkClaim> {
    const { sql } = this.ctx.storage;
    const now = Date.now();
    // Synchronous SQLite operations run in one turn. No other claimant can
    // interleave a refresh between the read and the write.
    let art: PodcastArtwork | undefined;
    for (const entry of sql.exec<{ art: string | null }>(
      "SELECT art FROM artwork WHERE show = ? AND digest = ? AND until > ?",
      show,
      digest,
      now,
    )) {
      if (!entry.art) return {}; // A pre-upgrade refresh lease is still in progress.
      art = JSON.parse(entry.art) as PodcastArtwork;
    }
    const [entry] = [
      ...sql.exec<{ details: string | null; until: number }>(
        "SELECT details, until FROM feed_overlay WHERE show = ? AND digest = ?",
        show,
        digest,
      ),
    ];
    const saved = retained(entry?.details, now);
    const images = art;
    if (saved) art = { episodes: {}, ...images, ...menuFor(saved, selection) };
    if ((entry && entry.until > now) || (images && !recent)) return art ? { art } : {};
    const ticket = crypto.randomUUID();
    sql.exec(
      "INSERT OR REPLACE INTO feed_overlay (show, digest, ticket, until, details) VALUES (?, ?, ?, ?, ?)",
      show,
      digest,
      ticket,
      now + LEASE_MS,
      saved ? JSON.stringify(saved) : null,
    );
    return art ? { ticket, art } : { ticket };
  }

  /** Commit only the current lease's public projection, never XML, GUIDs or media addresses. */
  async ingestArtwork(
    show: number,
    ticket: string,
    art: PodcastArtwork,
    partial = false,
  ): Promise<void> {
    const { sql } = this.ctx.storage;
    const now = Date.now();
    const [lease] = [
      ...sql.exec<{ digest: string; details: string | null }>(
        "SELECT digest, details FROM feed_overlay WHERE show = ? AND ticket = ? AND until > ?",
        show,
        ticket,
        now,
      ),
    ];
    if (!lease) return;
    const { cover, episodes, recent, author, language, description } = art;
    const website = podcastWebsite(art.website);
    const saved = retained(lease.details, now);
    const last = saved?.current.details.recent;
    if (cover || Object.keys(episodes).length) {
      sql.exec(
        "INSERT OR REPLACE INTO artwork (show, digest, until, art) VALUES (?, ?, ?, ?)",
        show,
        lease.digest,
        now + IMAGE_MS,
        JSON.stringify({ cover, episodes }),
      );
    }
    if (saved && keepMenu(last, recent, partial)) {
      // The channel link belongs to both menus. Preserve their original
      // expiries, episode order and refresh backoff on an incomplete pull.
      let details = lease.details;
      if (website) {
        const update = (listing: Listing): Listing => ({
          ...listing,
          details: { ...listing.details, website },
        });
        details = JSON.stringify({
          current: update(saved.current),
          ...(saved.previous ? { previous: update(saved.previous) } : {}),
        });
      }
      sql.exec(
        "UPDATE feed_overlay SET details = ?, ticket = NULL WHERE show = ? AND ticket = ?",
        details,
        show,
        ticket,
      );
      return;
    }
    const changed =
      last && (last.length !== recent?.length || last.some((row, i) => row.id !== recent?.[i]?.id));
    const previous = changed ? saved?.current : saved?.previous;
    const cache: MenuCache = {
      current: {
        expires: now + KEEP_MS,
        details: {
          ...(recent ? { recent } : {}),
          ...(author ? { author } : {}),
          ...(language ? { language } : {}),
          ...(description ? { description } : {}),
          ...(website ? { website } : {}),
        },
      },
      ...(previous ? { previous } : {}),
    };
    const useful = recent?.length || author || language || description || website;
    sql.exec(
      "UPDATE feed_overlay SET details = ?, until = ?, ticket = NULL WHERE show = ? AND ticket = ?",
      useful ? JSON.stringify(cache) : null,
      now + (useful ? FRESH_MS : LEASE_MS),
      show,
      ticket,
    );
  }

  /**
   * Keeps a call.
   *
   * @param show - The show's Podcast Index number.
   * @param until - Until when its hub calls, 0 when it refused; absent when
   *   the call says that the feed changed.
   */
  async add(show: number, until?: number): Promise<void> {
    this.ctx.storage.sql.exec(
      "INSERT OR REPLACE INTO notices (show, lease, until) VALUES (?, ?, ?)",
      show,
      until === undefined ? 0 : 1,
      until ?? 0,
    );
  }

  /**
   * The calls after those a run has kept, which are deleted. The same
   * question again has the same answer and any newer calls, so a run that
   * lost the answer asks again.
   *
   * @param after - `last` of the calls that the run before has kept; 0 for all.
   * @returns The calls.
   */
  async take(after: number): Promise<HubNotices> {
    const { sql } = this.ctx.storage;
    sql.exec("DELETE FROM notices WHERE seq <= ?", after);
    const changed: number[] = [];
    const leases: HubLease[] = [];
    let last = after;
    for (const { seq, show, lease, until } of sql.exec<
      Record<"seq" | "show" | "lease" | "until", number>
    >("SELECT seq, show, lease, until FROM notices ORDER BY seq")) {
      last = seq;
      if (lease === 0) changed.push(show);
      else leases.push({ show, until });
    }
    return { last, changed, leases };
  }
}
