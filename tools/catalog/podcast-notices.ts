// Keeps what hubs say until the next hourly run reads it
// (docs/adr/global-catalog.md#hubs).
//
// Hubs call at any time and the feeds are checked once an hour. One Durable
// Object, named `notices`, holds at most two rows a show in between: that
// its feed changed, and until when its hub calls. So a hub that calls
// without end fills nothing.

import { DurableObject } from "cloudflare:workers";
import type { PodcastArtwork } from "./podcast-artwork.ts";

/** Result of a refresh claim on a separate artwork partition. */
interface ArtworkClaim {
  /** Only the claimant may complete this update. */
  readonly ticket?: string;
  /** Static public cover URLs, absent while loading or after an unsuccessful read. */
  readonly art?: PodcastArtwork;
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
    // "artwork-<part>" objects store only this table's rows. The "notices"
    // object and its import cursor remain independent, even for pinned shows.
    ctx.storage.sql.exec(`CREATE TABLE IF NOT EXISTS artwork (
      show INTEGER PRIMARY KEY,
      digest TEXT NOT NULL,
      until INTEGER NOT NULL,
      ticket TEXT,
      art TEXT
    )`);
  }

  /** Reuse a previous read or grant one caller ten minutes to refresh this show. */
  async claimArtwork(show: number, digest: string): Promise<ArtworkClaim> {
    const { sql } = this.ctx.storage;
    const now = Date.now();
    // Synchronous SQLite operations run in one turn. No other claimant can
    // interleave a refresh between the read and the write.
    for (const entry of sql.exec<{ art: string | null }>(
      "SELECT art FROM artwork WHERE show = ? AND digest = ? AND until > ?",
      show,
      digest,
      now,
    ))
      return entry.art ? { art: JSON.parse(entry.art) as PodcastArtwork } : {};
    const ticket = crypto.randomUUID();
    sql.exec(
      "INSERT OR REPLACE INTO artwork (show, digest, ticket, until) VALUES (?, ?, ?, ?)",
      show,
      digest,
      ticket,
      now + 600_000,
    );
    return { ticket };
  }

  /** Store recovered covers for a week. A stale response cannot replace a newer feed's data. */
  async ingestArtwork(show: number, ticket: string, art: PodcastArtwork): Promise<void> {
    if (!art.cover && !Object.keys(art.episodes).length) return;
    this.ctx.storage.sql.exec(
      "UPDATE artwork SET art = ?, until = ?, ticket = NULL WHERE show = ? AND ticket = ?",
      JSON.stringify(art),
      Date.now() + 7 * 86_400_000,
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
