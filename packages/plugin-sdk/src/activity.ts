/**
 * `env.ACTIVITY` and `env.PATRONS`: what patrons did with books, changing it
 * for one of them, and who they are.
 *
 * A plugin asks for each part under `[bindings]` in `plugin.toml`, and an
 * Administrator approves reading and changing it apart. The host decides
 * every call; what this module installs on `env` only follows the approval.
 *
 * @module
 */

import type {
  BookRef,
  ActivityChange,
  ActivityChanged,
  ActivityEdit,
  ActivityEntry,
  ActivityFollowRef,
  ActivityKind,
  ActivityOutcome,
  ActivityPage,
  ActivityQuery,
  ActivityRemove,
  FinishedSet,
  FollowEntry,
  PatronLinkParams,
  PatronLinkUrl,
  PatronListParams,
  PatronPage,
  PositionSet,
  ProgressEntry,
  RatingEntry,
  RatingSet,
  ReadingStatusEntry,
  ReadingStatusSet,
  RedeemCodeParams,
  ReviewEntry,
  ReviewSet,
  WishAdd,
  WishEntry,
} from "./generated.js";

/** A change with the patron it is made for, as events and `env.PATRONS` name them. */
export type ForPatron<T> = T & {
  /** The patron to act for. */
  patronId: string;
};

/** What to look up on a part of {@link ActivityBinding}. */
export type ActivityListOptions = Omit<ActivityQuery, "kind">;

/** One page of a lookup. */
export interface ActivityEntries<T> {
  /** The entries, in an order that says nothing about who they belong to. */
  entries: T[];
  /** Pass it to read the next page; absent on the last one. */
  cursor?: string;
}

/** `env.ACTIVITY.wishlist`: the books patrons wish for. */
export interface WishlistActivity {
  /**
   * Looks up open wishes (`activity.wishlist:read`).
   *
   * @param options - Which wishes, and where to continue.
   * @returns One page.
   */
  list(options?: ActivityListOptions): Promise<ActivityEntries<WishEntry>>;
  /**
   * Wishes for a book (`activity.wishlist:write`). A book the library does
   * not know is looked up in the stores by its `asin`, `isbn` or
   * `productId`.
   *
   * @param wish - The patron, the book, and what to show until a store answers.
   * @returns `unchanged` when the patron already wished for it.
   */
  add(wish: ForPatron<WishAdd>): Promise<ActivityOutcome>;
  /**
   * Stops wishing for a book (`activity.wishlist:write`).
   *
   * @param wish - The patron and the book.
   * @returns `unchanged` when there was no such wish.
   */
  remove(wish: ForPatron<{ book: BookRef }>): Promise<ActivityOutcome>;
}

/** `env.ACTIVITY.follows`: the series, authors and narrators patrons follow. */
export interface FollowsActivity {
  /**
   * Looks up follows (`activity.follows:read`).
   *
   * @param options - Whose follows, and where to continue; `workId` is refused.
   * @returns One page.
   */
  list(options?: ActivityListOptions): Promise<ActivityEntries<FollowEntry>>;
  /**
   * Follows a series, author or narrator (`activity.follows:write`).
   *
   * @param follow - The patron and what to follow.
   * @returns `unchanged` when the patron already follows it.
   */
  add(follow: ForPatron<ActivityFollowRef>): Promise<ActivityOutcome>;
  /**
   * Stops following one (`activity.follows:write`).
   *
   * @param follow - The patron and what to stop following.
   * @returns `unchanged` when the patron did not follow it.
   */
  remove(follow: ForPatron<ActivityFollowRef>): Promise<ActivityOutcome>;
}

/** `env.ACTIVITY.progress`: how far patrons are, and their shelves. */
export interface ProgressActivity {
  /**
   * Looks up positions (`activity.progress:read`).
   *
   * @param options - Which positions, and where to continue.
   * @returns One page.
   */
  list(options?: ActivityListOptions): Promise<ActivityEntries<ProgressEntry>>;
  /**
   * Looks up reading statuses (`activity.progress:read`).
   *
   * @param options - Which statuses, and where to continue.
   * @returns One page.
   */
  listStatuses(options?: ActivityListOptions): Promise<ActivityEntries<ReadingStatusEntry>>;
  /**
   * Sets how far a patron is (`activity.progress:write`).
   *
   * @param position - The patron, the book and the position.
   * @returns `outdated` when the library holds a newer position.
   */
  setPosition(position: ForPatron<PositionSet>): Promise<ActivityOutcome>;
  /**
   * Marks a book finished, or not (`activity.progress:write`).
   *
   * @param finished - The patron, the book and whether it is finished.
   * @returns `outdated` when the library holds a newer change.
   */
  setFinished(finished: ForPatron<FinishedSet>): Promise<ActivityOutcome>;
  /**
   * Puts a book on a shelf, or takes it off (`activity.progress:write`).
   *
   * @param status - The patron, the book and the shelf.
   * @returns `outdated` when the library holds a newer change.
   */
  setStatus(status: ForPatron<ReadingStatusSet>): Promise<ActivityOutcome>;
}

/** `env.ACTIVITY.ratings`: the stars patrons gave books. */
export interface RatingsActivity {
  /**
   * Looks up ratings (`activity.ratings:read`).
   *
   * @param options - Which ratings, and where to continue.
   * @returns One page.
   */
  list(options?: ActivityListOptions): Promise<ActivityEntries<RatingEntry>>;
  /**
   * Rates a book (`activity.ratings:write`). A rating left out is kept.
   *
   * @param rating - The patron, the book and the stars.
   * @returns `outdated` when the library holds a newer rating.
   */
  save(rating: ForPatron<RatingSet>): Promise<ActivityOutcome>;
  /**
   * Removes the ratings of a book (`activity.ratings:write`).
   *
   * @param rating - The patron and the book.
   * @returns `unchanged` when there was none.
   */
  remove(rating: ForPatron<ActivityRemove>): Promise<ActivityOutcome>;
}

/** `env.ACTIVITY.reviews`: which books patrons reviewed. */
export interface ReviewsActivity {
  /**
   * Looks up reviews (`activity.reviews:read`). The text is not handed out.
   *
   * @param options - Which reviews, and where to continue.
   * @returns One page.
   */
  list(options?: ActivityListOptions): Promise<ActivityEntries<ReviewEntry>>;
  /**
   * Writes a review (`activity.reviews:write`). It stays in the library.
   *
   * @param review - The patron, the book and the text.
   * @returns `outdated` when the library holds a newer review.
   */
  save(review: ForPatron<ReviewSet>): Promise<ActivityOutcome>;
  /**
   * Removes a review (`activity.reviews:write`).
   *
   * @param review - The patron and the book.
   * @returns `unchanged` when there was none.
   */
  remove(review: ForPatron<ActivityRemove>): Promise<ActivityOutcome>;
}

/**
 * `ACTIVITY` binding, present when an Administrator approved any of the
 * plugin's `[bindings.activity.*]` rows, or an event row that reads the same
 * area. A part is present when reading or changing it is approved.
 *
 * Every method throws a `PluginError`: `forbidden` for what was not
 * approved, `invalid_params` for a malformed call, `not_found` for a book or
 * patron the library does not know, `rate_limited` past
 * `ACTIVITY_CALLS_PER_MINUTE`, `unavailable` when it is worth trying again.
 *
 * @example
 * ```ts
 * const outcome = await env.ACTIVITY?.wishlist?.add({ patronId, book: { asin } });
 * ```
 */
export interface ActivityBinding {
  /** The books patrons wish for. */
  wishlist?: WishlistActivity;
  /** What patrons follow. */
  follows?: FollowsActivity;
  /** How far patrons are, and their shelves. */
  progress?: ProgressActivity;
  /** The stars patrons gave. */
  ratings?: RatingsActivity;
  /** Which books patrons reviewed. */
  reviews?: ReviewsActivity;
}

/**
 * `PATRONS` binding, present when an Administrator approved `[bindings.patrons]`.
 *
 * Each call counts against `PATRON_CALLS_PER_MINUTE`; what is not approved
 * throws a `PluginError` `forbidden`.
 *
 * @example
 * ```ts
 * const patronId = await env.PATRONS?.linked(discordUserId);
 * if (!patronId) {
 *   const link = await env.PATRONS?.linkUrl({ externalId: discordUserId, label: "@riley" });
 *   // Send link.url to that person, and to nobody else.
 * }
 * ```
 */
export interface PatronsBinding {
  /**
   * Lists the active patrons by name (`patrons:read`).
   *
   * @param params - Where to continue, and how many.
   * @returns One page.
   */
  list(params?: PatronListParams): Promise<PatronPage>;
  /**
   * Makes a one-time address that links an outside account to the patron who
   * opens and confirms it (`patrons:write`).
   *
   * @param params - The outside account's id, and the name the patron knows it by.
   * @returns The address, to be handed to that person alone.
   */
  linkUrl(params: PatronLinkParams): Promise<PatronLinkUrl>;
  /**
   * Finds the patron an outside account is linked to (`patrons:write`).
   *
   * @param externalId - The outside account's id.
   * @returns The patron, or `undefined` when it is linked to nobody.
   */
  linked(externalId: string): Promise<string | undefined>;
  /**
   * Removes the link of an outside account, if there is one (`patrons:write`).
   *
   * @param externalId - The outside account's id.
   */
  unlink(externalId: string): Promise<void>;
  /**
   * Uses up a link code someone made in the web app (`patrons:write`). A
   * patron's code links the account it was typed from to them. A code that
   * does not work, or is mistyped, throws a `PluginError` `not_found`.
   *
   * @param params - The code or its hash and, for a patron's, the account.
   * @returns Whom the account is now linked to; `undefined` for a library's code.
   */
  redeemCode(params: RedeemCodeParams): Promise<string | undefined>;
}

/** Methods of the adapter's activity grant that cross the RPC hop. */
export const ACTIVITY_METHODS = [
  "list",
  "change",
  "patrons",
  "linkUrl",
  "linked",
  "unlink",
  "redeemCode",
] as const;

/** Runs one of {@link ACTIVITY_METHODS} in the adapter. */
export type ActivityCall = (
  method: (typeof ACTIVITY_METHODS)[number],
  argument: unknown,
) => Promise<unknown>;

/** Posts a JSON body to the host's granted channel and answers its JSON. */
export type ActivityPost = (path: string, body: unknown) => Promise<unknown>;

/**
 * The adapter's side of both bindings, over the host's granted channel.
 *
 * @param post - Sends one call.
 * @returns The {@link ACTIVITY_METHODS}, each with one argument.
 */
export function activityTransport(
  post: ActivityPost,
): Record<(typeof ACTIVITY_METHODS)[number], (argument: unknown) => Promise<unknown>> {
  return {
    list: (query) => post("/activity/list", query),
    change: (edit) => post("/activity/change", edit),
    patrons: (params) => post("/patrons/list", params),
    linkUrl: (params) => post("/patrons/link", params),
    linked: (externalId) => post("/patrons/linked", { externalId }),
    unlink: (externalId) => post("/patrons/unlink", { externalId }),
    redeemCode: (params) => post("/patrons/redeem", params),
  };
}

/** The value of the `kind` member of a change. */
type ChangeValue<K extends ActivityChange["kind"]> = Extract<ActivityChange, { kind: K }>["value"];

/** The value of the `kind` member of an entry. */
type EntryValue<K extends ActivityKind> = Extract<ActivityEntry, { kind: K }>["value"];

/**
 * Builds `env.ACTIVITY` with the parts the Administrator approved.
 *
 * @param call - Runs a method in the adapter.
 * @param scopes - Approved consent scopes.
 * @returns The binding, or `undefined` when no part is approved.
 */
export function activityBinding(
  call: ActivityCall,
  scopes: readonly string[],
): ActivityBinding | undefined {
  const lister =
    <K extends ActivityKind>(kind: K) =>
    async (options: ActivityListOptions = {}): Promise<ActivityEntries<EntryValue<K>>> => {
      const page = (await call("list", { ...options, kind })) as ActivityPage;
      const entries = page.entries
        .filter((entry): entry is Extract<ActivityEntry, { kind: K }> => entry.kind === kind)
        .map((entry) => entry.value as EntryValue<K>);
      return page.cursor ? { entries, cursor: page.cursor } : { entries };
    };
  const change = async (patronId: string, change: ActivityChange): Promise<ActivityOutcome> => {
    const edit: ActivityEdit = { patronId, change };
    return ((await call("change", edit)) as ActivityChanged).outcome;
  };
  const changer =
    <K extends ActivityChange["kind"]>(kind: K) =>
    ({ patronId, ...value }: ForPatron<ChangeValue<K>>): Promise<ActivityOutcome> =>
      change(patronId, { kind, value } as unknown as ActivityChange);
  const approved = (area: string): boolean =>
    scopes.includes(`activity.${area}:read`) || scopes.includes(`activity.${area}:write`);

  const binding: ActivityBinding = {};
  if (approved("wishlist")) {
    binding.wishlist = Object.freeze<WishlistActivity>({
      list: lister("wish"),
      add: changer("addWish"),
      remove: ({ patronId, book }) => change(patronId, { kind: "removeWish", value: book }),
    });
  }
  if (approved("follows")) {
    binding.follows = Object.freeze<FollowsActivity>({
      list: lister("follow"),
      add: changer("addFollow"),
      remove: changer("removeFollow"),
    });
  }
  if (approved("progress")) {
    binding.progress = Object.freeze<ProgressActivity>({
      list: lister("progress"),
      listStatuses: lister("readingStatus"),
      setPosition: changer("setPosition"),
      setFinished: changer("setFinished"),
      setStatus: changer("setReadingStatus"),
    });
  }
  if (approved("ratings")) {
    binding.ratings = Object.freeze<RatingsActivity>({
      list: lister("rating"),
      save: changer("setRating"),
      remove: changer("removeRating"),
    });
  }
  if (approved("reviews")) {
    binding.reviews = Object.freeze<ReviewsActivity>({
      list: lister("review"),
      save: changer("setReview"),
      remove: changer("removeReview"),
    });
  }
  return Object.keys(binding).length > 0 ? Object.freeze(binding) : undefined;
}

/**
 * Builds `env.PATRONS`.
 *
 * @param call - Runs a method in the adapter.
 * @param scopes - Approved consent scopes.
 * @returns The binding, or `undefined` when neither scope is approved.
 */
export function patronsBinding(
  call: ActivityCall,
  scopes: readonly string[],
): PatronsBinding | undefined {
  if (!scopes.includes("patrons:read") && !scopes.includes("patrons:write")) return undefined;
  return Object.freeze<PatronsBinding>({
    list: async (params = {}) => (await call("patrons", params)) as PatronPage,
    linkUrl: async (params) => (await call("linkUrl", params)) as PatronLinkUrl,
    linked: async (externalId) =>
      ((await call("linked", externalId)) as { patronId?: string | null }).patronId || undefined,
    unlink: async (externalId) => {
      await call("unlink", externalId);
    },
    redeemCode: async (params) =>
      ((await call("redeemCode", params)) as { patronId?: string | null }).patronId || undefined,
  });
}
