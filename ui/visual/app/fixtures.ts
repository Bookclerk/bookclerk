/**
 * Sample API answers for the web app's page screenshots (app.spec.ts): one
 * small library (public-domain books on two storefronts, an owner, two
 * patrons and a branch) seen at a fixed time, so a screenshot changes only
 * when the app's layout does.
 *
 * Every JSON answer is checked against the daemon's OpenAPI document
 * (openapi.ts) before the app sees it.
 */

import { statsAnswers } from "./stats.ts";
import { chosenThemeAnswers, plainThemeAnswers, themeListAnswers } from "./themes.ts";

/** The fixed "now" every page is rendered at, ISO 8601 UTC. */
export const NOW = "2026-01-15T12:00:00Z";

/** NOW as Unix milliseconds. */
export const NOW_MS = Date.parse(NOW);

/**
 * An ISO timestamp some time before NOW.
 *
 * @param minutes - Minutes before NOW.
 * @returns The timestamp.
 */
function ago(minutes: number): string {
  return new Date(NOW_MS - minutes * 60_000).toISOString().replace(".000Z", "Z");
}

/** Minutes in an hour. */
const HOUR = 60;

/** A link code just made. */
const LINK_CODE = { code: "7K3M-9QXT", expires_at: ago(-10) };

/** Minutes in a day. */
const DAY = 1440;

/** Who the page is rendered for. */
export type Viewer = "owner" | "operator" | "signed-out";

/** One answer to an API request. */
export type Answer = {
  /** HTTP status; default 200. */
  status?: number;
  /** JSON body, checked against the OpenAPI document. */
  json?: unknown;
  /** A non-JSON body (an image or a style sheet), with its content type. */
  body?: { contentType: string; text: string | Buffer };
};

/** One book in the sample library. */
type Book = {
  /** Work id. */
  id: string;
  /** Edition id, also its cover's key. */
  edition: string;
  /** Title. */
  title: string;
  /** Authors, comma-separated. */
  authors: string;
  /** Narrators, comma-separated. */
  narrators: string;
  /** Series name, if any. */
  series?: string;
  /** Position in the series. */
  position?: string;
  /** Length in minutes. */
  minutes: number;
  /** Where the copy is. */
  status: "acquired" | "downloading" | "queued" | "not_acquired" | "error";
  /** The storefront it was bought on. */
  store: "echo" | "libro";
  /** Days before NOW it was bought. */
  boughtDaysAgo: number;
};

/** The sample library, in title order. */
/** The axes of the owner's taste, the one that weighs most first. */
const TASTE_AXES = [
  { id: "ax_3f9c1d2e4a", name: "Fantasy", score: 0.82, strength: 1, books: 4 },
  { id: "ax_9a8b7c6d5e", name: "Science Fiction", score: 0.55, strength: 0.81, books: 3 },
  { id: "ax_1b2c3d4e5f", name: "Mystery", score: 0.18, strength: 0.62, books: 2 },
  { id: "ax_6e5d4c3b2a", name: "Like SPQR", score: 0, position: -0.6, strength: 0.5, books: 2 },
  { id: "ax_0f1e2d3c4b", name: "New York Times bestseller", score: 0.34, strength: 0.41, books: 2 },
];

const BOOKS: Book[] = [
  {
    id: "w-alice",
    edition: "e-alice",
    title: "Alice's Adventures in Wonderland",
    authors: "Lewis Carroll",
    narrators: "Ada Quill",
    minutes: 172,
    status: "acquired",
    store: "echo",
    boughtDaysAgo: 120,
  },
  {
    id: "w-dracula",
    edition: "e-dracula",
    title: "Dracula",
    authors: "Bram Stoker",
    narrators: "Theo Marsh, Ada Quill",
    minutes: 941,
    status: "acquired",
    store: "libro",
    boughtDaysAgo: 64,
  },
  {
    id: "w-frankenstein",
    edition: "e-frankenstein",
    title: "Frankenstein; or, The Modern Prometheus",
    authors: "Mary Shelley",
    narrators: "Iris Vale",
    minutes: 518,
    status: "downloading",
    store: "echo",
    boughtDaysAgo: 2,
  },
  {
    id: "w-moby",
    edition: "e-moby",
    title: "Moby-Dick",
    authors: "Herman Melville",
    narrators: "Theo Marsh",
    minutes: 1458,
    status: "acquired",
    store: "libro",
    boughtDaysAgo: 300,
  },
  {
    id: "w-pride",
    edition: "e-pride",
    title: "Pride and Prejudice",
    authors: "Jane Austen",
    narrators: "Iris Vale",
    minutes: 707,
    status: "acquired",
    store: "echo",
    boughtDaysAgo: 41,
  },
  {
    id: "w-sherlock",
    edition: "e-sherlock",
    title: "The Adventures of Sherlock Holmes",
    authors: "Arthur Conan Doyle",
    narrators: "Theo Marsh",
    series: "Sherlock Holmes",
    position: "3",
    minutes: 626,
    status: "queued",
    store: "libro",
    boughtDaysAgo: 1,
  },
  {
    id: "w-hound",
    edition: "e-hound",
    title: "The Hound of the Baskervilles",
    authors: "Arthur Conan Doyle",
    narrators: "Theo Marsh",
    series: "Sherlock Holmes",
    position: "5",
    minutes: 381,
    status: "acquired",
    store: "libro",
    boughtDaysAgo: 90,
  },
  {
    id: "w-time",
    edition: "e-time",
    title: "The Time Machine",
    authors: "H. G. Wells",
    narrators: "Ada Quill",
    minutes: 215,
    status: "error",
    store: "echo",
    boughtDaysAgo: 7,
  },
  {
    id: "w-treasure",
    edition: "e-treasure",
    title: "Treasure Island",
    authors: "Robert Louis Stevenson",
    narrators: "Iris Vale",
    minutes: 412,
    status: "acquired",
    store: "echo",
    boughtDaysAgo: 200,
  },
  {
    id: "w-war",
    edition: "e-war",
    title: "The War of the Worlds",
    authors: "H. G. Wells",
    narrators: "Theo Marsh",
    minutes: 383,
    status: "acquired",
    store: "libro",
    boughtDaysAgo: 150,
  },
];

/** Books the feed recommends and patrons wish for, not in the library. */
const SUGGESTIONS = [
  { title: "Middlemarch", authors: "George Eliot", narrators: "Iris Vale", minutes: 2120 },
  { title: "The Odyssey", authors: "Homer", narrators: "Theo Marsh", minutes: 690 },
  { title: "Jane Eyre", authors: "Charlotte Brontë", narrators: "Ada Quill", minutes: 1150 },
  {
    title: "Great Expectations",
    authors: "Charles Dickens",
    narrators: "Theo Marsh",
    minutes: 1100,
  },
  { title: "Little Women", authors: "Louisa May Alcott", narrators: "Iris Vale", minutes: 1150 },
  {
    title: "The Picture of Dorian Gray",
    authors: "Oscar Wilde",
    narrators: "Ada Quill",
    minutes: 500,
  },
  { title: "Kidnapped", authors: "Robert Louis Stevenson", narrators: "Theo Marsh", minutes: 520 },
  { title: "The Invisible Man", authors: "H. G. Wells", narrators: "Iris Vale", minutes: 300 },
].map((s, i) => ({ ...s, id: `w-s${i}`, key: `s${i}` }));

/**
 * What the stores answer to every catalog search, whatever its text: more
 * than one store and price a book, a held book, one held in another
 * recording, and some with little known about them.
 */
const STORE_RESULTS = [
  {
    key: "r-treasure",
    title: "Treasure Island",
    narrators: "Iris Vale",
    minutes: 412,
    genres: "Classics, Adventure",
    rating: 4.6,
    prices: { echo: 1299, libro: 1499 },
    held: { id: "w-treasure", as: "this_edition" },
  },
  {
    key: "s6",
    title: "Kidnapped",
    narrators: "Theo Marsh",
    minutes: 520,
    genres: "Classics, Adventure",
    rating: 4.3,
    series: "David Balfour",
    position: "1",
    prices: { echo: 1499 },
  },
  {
    key: "r-jekyll",
    title: "Strange Case of Dr Jekyll and Mr Hyde",
    narrators: "Ada Quill",
    minutes: 178,
    genres: "Classics, Horror, Science Fiction & Fantasy",
    rating: 4.4,
    prices: { echo: 799, libro: 899, chirp: 299 },
  },
  {
    key: "r-treasure-cast",
    title: "Treasure Island: A Full-Cast Dramatisation",
    narrators: "Theo Marsh, Iris Vale, Ada Quill and a full cast",
    minutes: 265,
    genres: "Adventure, Children's Audiobooks",
    rating: 4.1,
    prices: { libro: 1999 },
    held: { id: "w-treasure", as: "other_edition" },
  },
  {
    key: "r-catriona",
    title: "Catriona",
    narrators: "Theo Marsh",
    minutes: 640,
    genres: "Classics, Adventure",
    rating: 3.9,
    series: "David Balfour",
    position: "2",
    prices: { echo: 1499, libro: 1399, chirp: 499 },
  },
  {
    key: "r-arrow",
    title: "The Black Arrow",
    narrators: "Iris Vale",
    minutes: 545,
    genres: "Historical Fiction, Adventure",
    rating: 4,
    prices: { echo: 1299, chirp: 399 },
  },
  {
    key: "r-ballantrae",
    title: "The Master of Ballantrae: A Winter's Tale",
    narrators: "Ada Quill",
    minutes: 560,
    genres: "Classics",
    rating: 4.2,
    prices: { libro: 1699 },
  },
  {
    key: "r-verses",
    title: "A Child's Garden of Verses",
    narrators: null,
    minutes: 61,
    genres: "Poetry",
    rating: null,
    prices: { echo: 499, libro: 599 },
  },
  {
    key: "r-donkey",
    title: "Travels with a Donkey in the Cévennes",
    narrators: "Theo Marsh",
    minutes: 236,
    genres: "Travel & Tourism",
    rating: 3.4,
    prices: { chirp: 199 },
  },
  {
    key: "r-nights",
    title: "New Arabian Nights",
    narrators: "Iris Vale",
    minutes: 470,
    genres: "Classics, Short Stories",
    rating: 4.1,
    prices: { echo: null },
  },
] as const;

/**
 * How well the search results match the owner's taste. The rest came
 * without a match, which the page asks for.
 */
const STORE_MATCHES: Record<string, number> = {
  s6: 92,
  "r-jekyll": 86,
  "r-catriona": 81,
  "r-arrow": 67,
  "r-verses": 34,
};

/** The match a page is told of when it asks for a result that came without one. */
const LATE_MATCHES: Record<string, number> = {
  "The Master of Ballantrae: A Winter's Tale": 74,
};

/**
 * One store's offer for a search result.
 *
 * @param key - The result's key.
 * @param source - The store.
 * @param cents - Its price in cents, or null when only the page is known.
 * @returns The purchase hint.
 */
function storeOffer(key: string, source: string, cents: number | null) {
  return {
    source,
    product_id: `p-${key}`,
    url: `https://${source}.example.com/p-${key}`,
    price_cents: cents,
    currency: "USD",
    price_label: cents === null ? null : `$${(cents / 100).toFixed(2)}`,
  };
}

/**
 * A search result as the server sends it.
 *
 * @param r - The sample.
 * @returns The search hit.
 */
function storeHit(r: (typeof STORE_RESULTS)[number]) {
  const offers = Object.entries(r.prices).map(([s, cents]) => storeOffer(r.key, s, cents));
  const held = "held" in r ? r.held : null;
  return {
    work_key: r.key,
    title: r.title,
    authors: "Robert Louis Stevenson",
    narrators: r.narrators,
    cover_path: `/api/covers/${r.key}`,
    store_editions: offers.map(({ source, product_id }) => ({ source, product_id })),
    sources: offers.map((offer) => offer.source),
    length_minutes: r.minutes,
    language: "en",
    genres: r.genres,
    rating_overall: r.rating,
    rating_count: r.rating === null ? null : 410,
    description: `<p>${r.title} by Robert Louis Stevenson. A public-domain classic of the sea, the heather and the inn at the edge of the cove, in a new unabridged recording made for listening by the fire.</p>`,
    purchase_hints: offers,
    ...("series" in r ? { series: r.series, series_index: r.position } : {}),
    ...(r.key in STORE_MATCHES ? { taste_match: STORE_MATCHES[r.key] } : {}),
    ...(held ? { in_library: held.as, library_work_id: held.id } : {}),
  };
}

/** How well each of {@link SUGGESTIONS} matches the owner's taste on the wishlist, by its key. */
const SUGGESTION_MATCHES: Record<string, number> = {
  s0: 72,
  s1: 91,
  s2: 58,
  s4: 83,
  s5: 77,
  s6: 64,
};

/** The match a sample title carries; nothing for one that is not known. */
function storeMatch(key: string): { taste_match?: number } {
  const match = SUGGESTION_MATCHES[key];
  return match === undefined ? {} : { taste_match: match };
}

/** Cover colors, picked by a stable hash of the cover's key. */
const PALETTE = [
  ["#1f3a5f", "#f3e5c6"],
  ["#7a2e1f", "#f6e7d1"],
  ["#2f5d50", "#eef3e8"],
  ["#5b3a6b", "#f1e6f3"],
  ["#8a6d1d", "#fbf4dc"],
  ["#2b2b2b", "#e9e4d8"],
] as const;

/**
 * A plain generated cover: a colored card with the title, so pages with
 * covers lay out as they do with real ones. No store artwork is used.
 *
 * @param key - The cover's key (an edition id or a cover token).
 * @returns An SVG image.
 */
function cover(key: string): Answer {
  const book = BOOKS.find((b) => b.edition === key);
  const suggestion = SUGGESTIONS.find((s) => s.key === key);
  const result = STORE_RESULTS.find((r) => r.key === key);
  const translation = TRANSLATIONS.find((t) => t.work_key === key);
  const title = book?.title ?? suggestion?.title ?? result?.title ?? translation?.title ?? "";
  let hash = 0;
  for (const ch of key) hash = (hash * 31 + ch.charCodeAt(0)) >>> 0;
  const [bg, fg] = PALETTE[hash % PALETTE.length] ?? PALETTE[0];
  const words = title.split(" ");
  const lines: string[] = [];
  for (const word of words) {
    const last = lines.at(-1);
    if (last !== undefined && (last + " " + word).length <= 14)
      lines[lines.length - 1] = `${last} ${word}`;
    else lines.push(word);
  }
  const text = lines
    .slice(0, 5)
    .map(
      (line, i) =>
        `<text x="24" y="${70 + i * 34}" font-family="serif" font-size="28" font-weight="700" fill="${fg}">${line.replace(/&/g, "&amp;").replace(/</g, "&lt;")}</text>`,
    )
    .join("");
  return {
    body: {
      contentType: "image/svg+xml",
      text: `<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300" viewBox="0 0 300 300"><rect width="300" height="300" fill="${bg}"/><rect x="12" y="12" width="276" height="276" fill="none" stroke="${fg}" stroke-opacity="0.4" stroke-width="2"/>${text}</svg>`,
    },
  };
}

/**
 * A storefront's icon: a neutral monogram tile (no store artwork).
 *
 * @param id - Storefront id.
 * @returns An SVG image.
 */
function storeIcon(id: string): Answer {
  const letter = (id[0] ?? "?").toUpperCase();
  return {
    body: {
      contentType: "image/svg+xml",
      text: `<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128"><rect width="128" height="128" rx="24" fill="#2f5d50"/><text x="64" y="86" text-anchor="middle" font-family="sans-serif" font-size="64" font-weight="700" fill="#ffffff">${letter}</text></svg>`,
    },
  };
}

/**
 * The key of a plugin loaded from a folder, as development installs and the
 * hosted demo run them. No page may show it.
 *
 * @param id - The plugin.
 * @returns Its plugin key.
 */
export function folderKey(id: string): string {
  return `path:file:///opt/bookclerk/plugins/${id}`;
}

/** Plugin ids and what each is called. */
const PLUGIN_NAMES: Record<string, string> = {
  audiobookshelf: "Audiobookshelf",
  chirp: "Chirp",
  discord: "Discord",
  echo: "Echo Books",
  finished: "Finished",
  hardcover: "Hardcover",
  libro: "Libro.fm",
  "podcast-feed": "Podcast feed",
};

/** Deliveries in every state the Activity page lists: the plugin, the state, and what differs. */
const DELIVERIES: [string, string, Record<string, unknown>][] = [
  ["hardcover", "running", {}],
  ["audiobookshelf", "pending", { attemptCount: 0 }],
  [
    "discord",
    "dead_letter",
    {
      attemptCount: 5,
      errorMessage: `${folderKey("discord")}: the server refused the message (404)`,
    },
  ],
  ["podcast-feed", "pending", { hasCheckpoint: true, invocationSequence: 2 }],
  ["finished", "acked", { outcome: "ack" }],
];

/** The storefronts the sample library uses. */
const SOURCES = [
  {
    id: "echo",
    name: "Echo Books",
    auth: "password",
    open_titles: false,
    brand: { bg: "#2f5d50", fg: "#ffffff", accent: "#7fc8a9", logo: "" },
  },
  {
    id: "libro",
    name: "Libro.fm",
    auth: "password",
    open_titles: false,
    brand: { bg: "#1f3a5f", fg: "#ffffff", accent: "#8fb3e0", logo: "" },
  },
];

/** The signed-in owner. */
const OWNER = {
  id: 1,
  role: "owner",
  display_name: "Robin Reader",
  email: "robin@example.com",
  has_password: true,
  email_verified: true,
  has_avatar: false,
  avatar_source: "initials",
  gravatar_hash: null,
  sso_pictures: [],
};

/** Library members as the user list shows them. */
const USERS = [
  { ...OWNER, status: "active", login_name: "robin", online: true, last_active_at: ago(1) },
  {
    id: 2,
    role: "administrator",
    status: "active",
    display_name: "Sam Shelver",
    login_name: "sam",
    email: "sam@example.com",
    has_password: true,
    email_verified: false,
    has_avatar: false,
    avatar_source: "initials",
    sso_pictures: [],
    online: false,
    last_active_at: ago(3 * 60),
  },
  {
    id: 3,
    role: "member",
    status: "active",
    display_name: "Kit Patron",
    login_name: "kit",
    email: null,
    has_password: true,
    email_verified: false,
    has_avatar: false,
    avatar_source: "initials",
    sso_pictures: [],
    online: false,
    last_active_at: ago(2 * DAY),
  },
].map((u) => ({
  last_seen_at: u.last_active_at,
  listening: null,
  integrations: u.id === 1 ? [{ source: "echo", account_id: "robin@echo", label: "Robin" }] : [],
  controls: {
    link_accounts: true,
    download: u.role !== "member",
    edit_metadata: u.role !== "member",
    upload: true,
    request_books: true,
    see_prices: true,
  },
  identities: [],
  ...u,
}));

/** Node runtime status for a live node. */
function nodeStatus(id: string, cpu: number, guests: number) {
  return {
    node_id: id,
    incarnation: `${id}-1`,
    started_at: ago(6 * DAY),
    heartbeat_at: ago(0),
    heartbeat_ms: NOW_MS,
    interval_ms: 15_000,
    cpu_millicores: 4000,
    memory_bytes: 8 * 2 ** 30,
    cpu_budget_millicores: 3000,
    memory_budget_bytes: 6 * 2 ** 30,
    schedulable: true,
    cpu_used_millicores: cpu,
    memory_available_bytes: 5 * 2 ** 30,
    files_dir_free_bytes: 420 * 2 ** 30,
    reserved: { memory_bytes: 512 * 2 ** 20, cpu_millicores: 500 },
    running_guests: guests,
    availability_ppm: 999_200,
    online_since_ms: NOW_MS - 6 * DAY * 60_000,
    cache_bytes: 3 * 2 ** 30,
    cache_budget_bytes: 10 * 2 ** 30,
    cache_swept_ms: NOW_MS - 3_600_000,
    public_origin: null,
  };
}

/** The library's nodes: this server and a patron's branch. */
const NODES = [
  {
    node_id: "node-main",
    library_id: "lib-1",
    created_at: ago(400 * DAY),
    heartbeat_at: ago(0),
    software_version: "0.4.0",
    schema_state: "current",
    compatible: true,
    target: "x86_64-unknown-linux-gnu",
    labels: ["storage"],
    implicit_labels: ["os:linux", "arch:x86_64"],
    live: true,
    runtime: {
      label: "Living room server",
      cpu_budget_percent: 75,
      memory_budget_percent: 75,
      schedulable: true,
    },
    status: nodeStatus("node-main", 820, 3),
    this_node: true,
    kind: "shared",
    relationship: "shared_branch",
    needs_confirmation: false,
    owner_user_id: 1,
    owner: { user_id: 1, display_name: "Robin Reader", role: "owner" },
  },
  {
    node_id: "node-kit",
    library_id: "lib-1",
    created_at: ago(30 * DAY),
    heartbeat_at: ago(1),
    software_version: "0.4.0",
    schema_state: "current",
    compatible: true,
    target: "aarch64-apple-darwin",
    labels: [],
    implicit_labels: ["os:macos", "arch:aarch64"],
    live: true,
    runtime: {
      label: "Kit's laptop",
      cpu_budget_percent: 25,
      memory_budget_percent: 25,
      schedulable: true,
    },
    status: nodeStatus("node-kit", 140, 1),
    this_node: false,
    kind: "branch",
    relationship: "remote_branch",
    needs_confirmation: false,
    owner_user_id: 3,
    share_books: true,
    include_branches: false,
    owner: { user_id: 3, display_name: "Kit Patron", role: "member" },
  },
  {
    node_id: "node-garage",
    library_id: "lib-1",
    created_at: ago(90 * DAY),
    heartbeat_at: ago(3 * DAY),
    software_version: "0.4.0",
    schema_state: "current",
    compatible: true,
    target: "x86_64-unknown-linux-gnu",
    labels: [],
    implicit_labels: ["os:linux", "arch:x86_64"],
    live: false,
    runtime: {
      label: "Garage server",
      cpu_budget_percent: 50,
      memory_budget_percent: 50,
      schedulable: true,
    },
    status: { ...nodeStatus("node-garage", 200, 0), heartbeat_at: ago(3 * DAY) },
    this_node: false,
    kind: "shared",
    relationship: "shared_branch",
    needs_confirmation: false,
    owner_user_id: null,
    owner: null,
  },
];

/** What every node list says the viewer may do. */
const NODE_CAPABILITIES = {
  scope: "all",
  can_edit_runtime: true,
  can_edit_labels: true,
  can_assign_owner: true,
};

/** A recommendation or wish for one suggestion. */
function suggestion(s: (typeof SUGGESTIONS)[number], i: number) {
  return {
    work_id: s.id,
    work_key: s.key,
    title: s.title,
    authors: s.authors,
    narrators: s.narrators,
    score: 0.9 - i * 0.05,
    // The last one has not been measured.
    ...(i < SUGGESTIONS.length - 1 ? { taste_match: 94 - i * 4 } : {}),
    reasons: [i % 2 ? "Narrated by someone you listen to" : "Popular with patrons"],
    purchase_hints: [
      {
        source: i % 2 ? "libro" : "echo",
        product_id: `p-${s.key}`,
        price_cents: 1499 + i * 100,
        currency: "USD",
        price_label: `$${(14.99 + i).toFixed(2)}`,
      },
    ],
    from_request: false,
    store_editions: [{ source: i % 2 ? "libro" : "echo", product_id: `p-${s.key}` }],
    cover_path: `/api/covers/${s.key}`,
    length_minutes: s.minutes,
    language: "en",
    wishers: [],
    wish_count: 0,
    // Kit's branch has the first suggestion: its details offer to ask for it.
    available_through:
      i === 0
        ? [
            {
              work_id: s.id,
              node_id: "node-kit",
              owner_name: "Kit",
              store: "libro",
              product_id: `p-${s.key}`,
            },
          ]
        : [],
  };
}

/** Store cards of books in languages the owner does not read. */
const TRANSLATIONS = [
  { title: "Der Hund der Baskervilles", language: "de" },
  { title: "Das Tal der Angst", language: "de" },
  { title: "Estudio en escarlata", language: "es" },
].map(({ title, language }, i) => ({
  ...suggestion(SUGGESTIONS[i]!, i),
  work_id: `w-${language}-${i}`,
  work_key: `${language}-${i}`,
  title,
  purchase_hints: [
    {
      source: "libro",
      product_id: `p-${language}-${i}`,
      price_cents: 1299,
      currency: "USD",
      price_label: "$12.99",
    },
  ],
  store_editions: [{ source: "libro", product_id: `p-${language}-${i}` }],
  cover_path: `/api/covers/${language}-${i}`,
  length_minutes: 380 + i * 25,
  available_through: [],
  authors: "Arthur Conan Doyle",
  language,
  taste_match: 70 - i * 6,
}));

/**
 * What the stores have of a narrator who does more than read: a book they
 * wrote and read themselves, a comic and a podcast.
 */
const ADA_QUILL_WORKS = [
  {
    title: "The Quiet Between Words",
    roles: ["author", "narrator"],
    formats: ["audiobook", "ebook", "print"],
  },
  { title: "Quill & Lantern, Volume One", roles: ["author"], formats: ["comic"] },
  { title: "Behind the Microphone", roles: ["author"], formats: ["podcast"] },
].map(({ title, roles, formats }, i) => ({
  roles,
  formats,
  card: {
    ...suggestion(SUGGESTIONS[i]!, i),
    work_id: `w-quill-${i}`,
    work_key: `quill-${i}`,
    title,
    authors: "Ada Quill",
    narrators: roles.includes("narrator") ? "Ada Quill" : null,
    cover_path: `/api/covers/quill-${i}`,
    purchase_hints: [],
    store_editions: [{ source: "libro", product_id: `p-quill-${i}` }],
    length_minutes: formats.includes("audiobook") ? 305 : null,
    available_through: [],
    taste_match: 77 - i * 5,
  },
}));

/**
 * One kind of recording on an author's page.
 *
 * @param kind - Narration or dramatisation.
 * @param language - Its language code.
 * @param count - How many recordings of the kind there are.
 * @param held - Whether the library has one.
 * @returns The row as the server sends it.
 */
function recordingCount(
  kind: "narration" | "dramatisation",
  language: string,
  count: number,
  held: boolean,
) {
  return {
    recording: { kind, abridged: false, language },
    count,
    held,
    other_language: language !== "en",
  };
}

/** What The Hound of the Baskervilles is recorded as. */
const HOUND_RECORDINGS = [
  recordingCount("narration", "en", 2, true),
  recordingCount("dramatisation", "en", 1, false),
  recordingCount("narration", "fr", 1, false),
];

/** Sessions the Account tab lists. */
const SESSIONS = [
  {
    kind: "portal",
    id: 11,
    created_at: ago(3 * DAY),
    expires_at: "2026-02-14T12:00:00Z",
    last_used_at: ago(0),
    is_current: true,
    client_label: "Firefox on Linux",
    device_type: "desktop",
    user_agent: null,
    channel: "browser",
  },
  {
    kind: "portal",
    id: 12,
    created_at: ago(10 * DAY),
    expires_at: "2026-02-04T12:00:00Z",
    last_used_at: ago(5 * 60),
    is_current: false,
    client_label: "Bookclerk on iPhone",
    device_type: "phone",
    user_agent: null,
    channel: "clerk",
  },
];

/** Every title the samples know: the library's books and the suggestions. */
const TITLES = [
  ...BOOKS.map((b) => ({ ...b, key: b.edition, store: b.store as string })),
  ...SUGGESTIONS.map((s, i) => ({ ...s, store: i % 2 ? "libro" : "echo" })),
];

/**
 * The queries of a batched lookup body.
 *
 * @param body - The request body.
 * @returns Each query's title.
 */
function queries(body: unknown): string[] {
  const list = (body as { queries?: { title?: unknown }[] } | null)?.queries ?? [];
  return list.map((q) => (typeof q.title === "string" ? q.title : ""));
}

/**
 * The store price of a title, when the samples have one.
 *
 * @param title - The title asked about.
 * @returns Its purchase hints and the best one.
 */
function hintsFor(title: string) {
  const t = TITLES.find((x) => x.title === title);
  const result = STORE_RESULTS.find((r) => r.title === title);
  if (!t && result) {
    const hints = storeHit(result).purchase_hints;
    const priced = hints.filter((h) => h.price_cents !== null);
    const best = [...priced].sort((x, y) => x.price_cents! - y.price_cents!)[0] ?? hints[0]!;
    return { hints, best, incomplete: false };
  }
  if (title === SIGN_OF_FOUR.title) {
    const best = {
      ...SIGN_OF_FOUR.purchase_hints[0]!,
      regular_price_cents: 1999,
      regular_price_label: "$19.99",
      sale_ends_at: "2099-01-03T12:00:00Z",
      credit_price: 1,
      credits_accepted: true,
    };
    return { hints: [best], best, incomplete: false };
  }
  const translation = TRANSLATIONS.find((card) => card.title === title);
  if (translation) {
    const hints = translation.purchase_hints;
    return { hints, best: hints[0]!, incomplete: false };
  }
  if (!t) return { hints: [], best: null, incomplete: false };
  const hint = {
    source: t.store,
    product_id: `p-${t.key}`,
    title: t.title,
    price_cents: 1499,
    currency: "USD",
    price_label: "$14.99",
    member_price_cents: 1199,
    member_price_label: "$11.99",
  };
  // The member price is the viewer's own: they have an account there.
  return { hints: [hint], best: hint, member_stores: [t.store], incomplete: false };
}

/**
 * What the sample store title cost at its store.
 *
 * @param title - The title asked about.
 * @returns Some months with two sales; no store for other titles.
 */
function priceHistoryFor(title: string) {
  const [hint] = SIGN_OF_FOUR.purchase_hints;
  const period = (from: string, until: string, cents: number, usual?: number) => ({
    from: `${from}T12:00:00Z`,
    until: `${until}T12:00:00Z`,
    price_cents: cents,
    price_label: `$${(cents / 100).toFixed(2)}`,
    ...(usual
      ? { regular_price_cents: usual, regular_price_label: `$${(usual / 100).toFixed(2)}` }
      : {}),
  });
  return {
    stores:
      hint && title === SIGN_OF_FOUR.title
        ? [
            {
              source: hint.source,
              product_id: hint.product_id,
              member: false,
              currency: "USD",
              periods: [
                period("2025-02-01", "2025-06-30", 1599),
                period("2025-07-01", "2025-07-10", 499, 1599),
                period("2025-07-11", "2025-10-31", 1999),
                period("2025-11-01", "2025-11-30", hint.price_cents ?? 1299, 1999),
              ],
            },
          ]
        : [],
  };
}

/**
 * Store metadata for a title, when the samples have one.
 *
 * @param title - The title asked about.
 * @returns Its metadata, or null.
 */
function metaFor(title: string) {
  const t = TITLES.find((x) => x.title === title);
  if (!t) return null;
  return {
    title: t.title,
    authors: t.authors,
    narrators: t.narrators,
    cover_path: `/api/covers/${t.key}`,
    description: `${t.title} by ${t.authors}, read in full by ${t.narrators}. A public-domain classic in a new unabridged recording.`,
    publisher: "Echo Audio",
    length_minutes: t.minutes,
    published_at: "2024-03-01",
    categories: "Fiction, Classics",
    language: "en",
    is_abridged: false,
    rating_overall: 4.5,
    rating_performance: 4.6,
    rating_story: 4.4,
    rating_count: 1280,
    review_count: 0,
    reviews: [],
  };
}

/** The sample books that come in more than sound, and the formats held. */
const MORE_FORMATS: Record<string, { all: string[]; held: string[] }> = {
  "w-dracula": { all: ["audiobook", "ebook", "print"], held: ["audiobook", "ebook"] },
  "w-frankenstein": { all: ["audiobook", "ebook"], held: ["audiobook"] },
  "w-time": { all: ["audiobook", "ebook", "comic"], held: ["audiobook", "ebook", "comic"] },
};

/** The scenarios whose library holds something else than audiobooks alone. */
const HOLDINGS: Partial<Record<Scenario, (b: Book) => { all: string[]; held: string[] }>> = {
  // Audiobooks, and some of the books in other formats too.
  formats: (b) => MORE_FORMATS[b.id] ?? AUDIOBOOK,
  // Audiobooks, and every other book as an eBook too.
  "two-formats": (b) =>
    BOOKS.indexOf(b) % 2 === 0
      ? { all: ["audiobook", "ebook"], held: ["audiobook", "ebook"] }
      : AUDIOBOOK,
  // Nothing to listen to.
  "ebooks-only": () => ({ all: ["ebook"], held: ["ebook"] }),
};

/** A book there is only the recording of. */
const AUDIOBOOK = { all: ["audiobook"], held: ["audiobook"] };

/** The variation the answer being made is for. */
let answering: Scenario | undefined;

/** The formats a sample book comes in, and those the library has. */
function formatsOf(b: Book): { all: string[]; held: string[] } {
  return (answering && HOLDINGS[answering]?.(b)) ?? AUDIOBOOK;
}

/** Whether a sample book is listened to in a format, or in any it is held in. */
function isHeard(b: Book, format: string | null): boolean {
  return format === null ? formatsOf(b).held.includes("audiobook") : format === "audiobook";
}

/**
 * The editions of a sample book beside the recording it is named for: its
 * other formats and, for Dracula, other versions of the recording.
 *
 * @param b - The book.
 * @returns The editions.
 */
function otherEditions(b: Book): Record<string, unknown>[] {
  const { all, held } = formatsOf(b);
  const edition = (key: string, over: Record<string, unknown>, isHeld = false) => ({
    id: `${b.edition}-${key}`,
    work_id: b.id,
    expression_id: `x-${b.id}-${key}`,
    expression_kind: "narration",
    language: "en",
    abridgement: "unabridged",
    media_kind: "audio",
    format: "audiobook",
    narrators: [],
    publisher: null,
    title: b.title,
    published_at: "2019-10-08",
    duration_minutes: null,
    // Acquired before the recording is, it would hide that the book failed.
    acquire_status: isHeld && b.status === "acquired" ? "acquired" : "not_acquired",
    identifiers: [],
    languages: [],
    listings: [
      {
        id: `l-${b.id}-${key}`,
        plugin_key: folderKey(b.store),
        store: b.store,
        marketplace: "us",
        product_id: `p-${b.edition}-${key}`,
        url: null,
        holdings: isHeld
          ? [
              {
                id: `h-${b.id}-${key}`,
                holder: {
                  kind: "account",
                  plugin_key: folderKey(b.store),
                  account_id: `robin@${b.store}`,
                },
                entitlement: "purchase",
                access: "available",
                purchased_at: ago(b.boughtDaysAgo * DAY),
                added_at: ago(b.boughtDaysAgo * DAY),
              },
            ]
          : [],
      },
    ],
    ...over,
  });
  const texts = all
    .filter((format) => format !== "audiobook")
    .map((format) =>
      edition(
        format,
        {
          expression_kind: format === "comic" ? "graphic" : "text",
          media_kind: format === "comic" ? "ebook" : format,
          format,
          publisher: "Quill & Ink",
        },
        held.includes(format),
      ),
    );
  if (answering !== "formats" || b.id !== "w-dracula") return texts;
  return [
    edition("cast", {
      expression_kind: "dramatisation",
      publisher: "Stage Left Audio",
      duration_minutes: 412,
    }),
    edition("reissue", {
      narrators: b.narrators.split(", "),
      publisher: "Old Oak Audio",
      published_at: "2011-05-26",
      duration_minutes: 938,
    }),
    edition("short", {
      narrators: ["Sam Hollis"],
      abridgement: "abridged",
      publisher: "Echo Audio",
      duration_minutes: 178,
    }),
    edition("de", {
      narrators: ["Greta Lindt"],
      language: "de",
      publisher: "Echo Audio",
      duration_minutes: 1004,
    }),
    ...texts,
  ];
}

/**
 * A work's detail page data.
 *
 * @param id - Work id.
 * @returns The detail, or null for an unknown work.
 */
function workDetail(id: string) {
  const b = BOOKS.find((x) => x.id === id);
  if (!b) return null;
  return {
    id: b.id,
    kind: "book",
    title: b.title,
    description: metaFor(b.title)?.description ?? null,
    authors: b.authors.split(", "),
    series: b.series ?? null,
    series_position: b.position ?? null,
    editions: [
      {
        id: b.edition,
        work_id: b.id,
        expression_id: `x-${b.id}`,
        expression_kind: "narration",
        language: "en",
        abridgement: "unabridged",
        media_kind: "audio",
        format: "audiobook",
        narrators: b.narrators.split(", "),
        publisher: "Echo Audio",
        title: b.title,
        published_at: "2024-03-01",
        duration_minutes: b.minutes,
        acquire_status: b.status,
        // The one book Audible knows, whose reviews its page shows.
        identifiers: b.id === "w-hound" ? [{ scheme: "asin", value: HOUND_ASIN }] : [],
        languages: [{ language: "en", expression_id: `x-${b.id}` }],
        listings: [
          {
            id: `l-${b.id}`,
            plugin_key: folderKey(b.store),
            store: b.store,
            marketplace: "us",
            product_id: `p-${b.edition}`,
            url: null,
            holdings: [
              {
                id: `h-${b.id}`,
                holder: {
                  kind: "account",
                  plugin_key: folderKey(b.store),
                  account_id: `robin@${b.store}`,
                },
                entitlement: "purchase",
                access: "available",
                purchased_at: ago(b.boughtDaysAgo * DAY),
                added_at: ago(b.boughtDaysAgo * DAY),
              },
            ],
          },
        ],
      },
      ...otherEditions(b),
    ],
    state: {
      is_finished: false,
      rating_overall: 4,
      rating_performance: 5,
      rating_story: 4,
      tags: null,
    },
    can_edit_state: true,
    genres: [
      { id: "literary-fiction", label: "Literary Fiction", facet: "genre" },
      { id: "classics", label: "Classics", facet: "form" },
    ],
    store_genres: [
      {
        plugin_key: folderKey(b.store),
        store: b.store,
        labels: ["Literature & Fiction > Classics", "Literature & Fiction > Literary Fiction"],
      },
      { plugin_key: null, labels: ["Fiction", "Sea Stories"] },
    ],
  };
}

/**
 * What the player gets for an edition: one track, the listener part way
 * through, two bookmarks and five chapters.
 *
 * @param editionId - The edition.
 * @returns Its playback manifest.
 */
function manifest(editionId: string) {
  const b = BOOKS.find((x) => x.edition === editionId) ?? BOOKS[1];
  const duration = (b?.minutes ?? 60) * 60_000;
  return {
    edition_id: editionId,
    work_id: b?.id ?? null,
    title: b?.title ?? "",
    playable: true,
    duration_ms: duration,
    tracks: [
      {
        index: 0,
        path: `/api/playback/sessions/play-1/stream/0`,
        content_type: "audio/mpeg",
        bitrate_kbps: 64,
        lossless: false,
      },
    ],
    progress: {
      edition_id: editionId,
      work_id: b?.id ?? null,
      position_ms: Math.round(duration * 0.42),
      duration_ms: duration,
      is_finished: false,
      started_at: ago(3 * DAY),
      updated_at: ago(20),
    },
    bookmarks: [
      {
        id: "bm-1",
        edition_id: editionId,
        position_ms: Math.round(duration * 0.1),
        title: "Chapter 5 opens",
        created_at: ago(2 * DAY),
      },
      {
        id: "bm-2",
        edition_id: editionId,
        position_ms: Math.round(duration * 0.38),
        title: "The storm",
        created_at: ago(DAY),
      },
    ],
    // Five chapters of equal length, the last ending where the book does.
    chapters: ["Jonathan Harker's Journal", "The Castle", "Lucy", "Whitby", "The Hunt"].map(
      (title, i) => ({
        title,
        start_ms: Math.round((duration * i) / 5),
        end_ms: Math.round((duration * (i + 1)) / 5),
        depth: 0,
      }),
    ),
    // One reading: no language to choose.
    language: null,
    languages: [],
  };
}

/**
 * How far the other patrons are in {@link manifest}'s five chapters: one
 * done, one ahead and one behind the listener.
 *
 * @param editionId - The edition.
 * @returns The listener's place and the others'.
 */
function editionPatrons(editionId: string) {
  const duration = (BOOKS.find((x) => x.edition === editionId)?.minutes ?? 60) * 60_000;
  const place = (share: number) => ({
    finished: share === 1,
    comparable: true,
    chapter: share === 1 ? null : Math.floor(share * 5) + 1,
    chapters_heard: Math.floor(share * 5),
    position_ms: Math.round(duration * share),
  });
  return {
    enabled: true,
    sharing: true,
    chapters: 5,
    you: place(0.42),
    safe_chapters: 1,
    patrons: [
      { patron: { user_id: 12, display_name: "Dana" }, place: place(1) },
      { patron: { user_id: 13, display_name: "Eli" }, place: place(0.71) },
      { patron: { user_id: 14, display_name: "Noor" }, place: place(0.3) },
    ],
  };
}

/**
 * Where the listener stopped in earlier sittings with an edition.
 *
 * @param editionId - The edition.
 * @returns Two places, the latest first.
 */
function heardPlaces(editionId: string) {
  const duration = (BOOKS.find((x) => x.edition === editionId)?.minutes ?? 60) * 60_000;
  return {
    places: [
      {
        session_id: "heard-2",
        position_ms: Math.round(duration * 0.33),
        at: ago(DAY),
        player: "app",
        player_name: "Robin's phone",
      },
      {
        session_id: "heard-1",
        position_ms: Math.round(duration * 0.2),
        at: ago(3 * DAY),
        player: "web",
        player_name: "Web (Firefox)",
      },
    ],
  };
}

/**
 * The plugins Settings lists: an S3 destination the library scheduler
 * places on two storage nodes (expanded on one page to show its settings,
 * a table among them), the local folder, and a storefront not yet deployed
 * whose network access needs approving.
 */
const PLUGINS = [
  {
    id: "s3",
    family: "output",
    name: "S3 output",
    version: "0.2.0",
    entrypoints: ["storage"],
    plugin_key: "s3",
    description: "Stores your audiobooks in an Amazon S3 bucket or any S3-compatible storage.",
    provenance: "platform_bundled",
    display_name: "S3 output",
    plugin_instance_id: "s3-default",
    is_default: true,
    config_revision: 4,
    deployment: {
      deployment_id: "d-s3",
      node_id: "node-main",
      desired: "placed",
      revision: 4,
      status: "running",
      applied_config_revision: 4,
      observed_at: ago(1),
    },
    placement: {
      replicas: 2,
      constraints: ["storage"],
      revision: 2,
      placed: 1,
      detail: "1 of 2 placed: only one live node has the storage label",
      scheduled_at: ago(30),
      updated_at: ago(30),
    },
    storage_sync: {
      feed_state: "healthy",
      feed_checked_at: ago(2),
      listed_at: ago(6 * 60),
      next_listing_at: "2026-01-16T06:00:00Z",
      listing_in_progress: false,
      objects: 1284,
    },
    present_on: ["node-main"],
    settings: [
      { key: "bucket", label: "Bucket", value: "robin-audiobooks", value_type: "string" },
      {
        key: "region",
        label: "Region",
        value: "eu-central-1",
        value_type: "string",
        choices: [
          { value: "us-east-1", label: "US East (N. Virginia)" },
          { value: "eu-central-1", label: "EU (Frankfurt)" },
        ],
      },
      {
        key: "secret_access_key",
        label: "Secret access key",
        value: "",
        value_type: "string",
        secret: true,
        secret_set: true,
      },
      {
        key: "prefixes",
        label: "Folder per collection",
        value_type: "table",
        value: JSON.stringify([
          { collection: "Classics", prefix: "classics/" },
          { collection: "Mysteries", prefix: "mysteries/" },
        ]),
        columns: [
          { key: "collection", label: "Collection", value_type: "string", required: true },
          { key: "prefix", label: "Prefix", value_type: "string", default: "books/" },
        ],
      },
    ],
  },
  {
    id: "local",
    family: "output",
    name: "Local output",
    version: "0.1.0",
    entrypoints: ["storage"],
    plugin_key: "local",
    description: "Stores your audiobooks in a folder on this computer.",
    provenance: "platform_bundled",
    display_name: "Local output",
    plugin_instance_id: "local-default",
    is_default: true,
    config_revision: 1,
    deployment: {
      deployment_id: "d-local",
      node_id: "node-main",
      desired: "present",
      revision: 1,
      status: "running",
      applied_config_revision: 1,
      observed_at: ago(1),
    },
    storage_sync: {
      feed_state: "gap",
      feed_error: "The folder watcher missed events; a full listing is queued.",
      feed_checked_at: ago(5),
      listed_at: ago(DAY),
      listing_in_progress: true,
      objects: 312,
    },
    present_on: ["node-main"],
    settings: [{ key: "root", label: "Folder", value: "/srv/audiobooks", value_type: "string" }],
  },
  {
    id: "echo",
    family: "source",
    name: "Echo Books",
    version: "0.4.0",
    entrypoints: ["storefront"],
    plugin_key: folderKey("echo"),
    provenance: "local_development",
    display_name: "Echo Books",
    plugin_instance_id: "echo-default",
    is_default: true,
    config_revision: 1,
    deployment: null,
    present_on: [],
    settings: [],
  },
  {
    id: "libro",
    family: "source",
    name: "Libro.fm",
    version: "0.2.0",
    entrypoints: ["storefront"],
    plugin_key: folderKey("libro"),
    provenance: "local_development",
    plugin_instance_id: "libro-default",
    is_default: true,
    config_revision: 1,
    deployment: {
      deployment_id: "d-libro",
      node_id: "node-main",
      desired: "present",
      revision: 1,
      status: "healthy",
      applied_config_revision: 1,
      observed_at: ago(1),
    },
    present_on: ["node-main"],
    settings: [
      {
        key: "audio_files",
        label: "Audio files",
        value: "m4b",
        value_type: "string",
        choices: [
          { value: "m4b", label: "M4B when there is one" },
          { value: "mp3", label: "MP3" },
        ],
      },
      { key: "parallel", label: "Books checked at once", value: "4", value_type: "number" },
    ],
  },
  {
    id: "email",
    family: "integration",
    name: "Email (SMTP)",
    version: "0.2.0",
    entrypoints: ["notifier"],
    plugin_key: "email",
    provenance: "platform_bundled",
    display_name: "Email",
    plugin_instance_id: "email-1",
    is_default: true,
    config_revision: 1,
    deployment: {
      deployment_id: "d-email",
      node_id: "node-main",
      desired: "present",
      revision: 1,
      status: "healthy",
      applied_config_revision: 1,
      observed_at: ago(1),
    },
    present_on: ["node-main"],
    deliverability_check: true,
    settings: [
      { key: "host", label: "Mail server", value: "smtp.example.org", value_type: "string" },
      { key: "tls", label: "Encrypt the connection", value: "true", value_type: "boolean" },
    ],
  },
  {
    id: "sqlite",
    family: "database",
    name: "SQLite",
    version: "0.1.0",
    entrypoints: ["databaseAdapter"],
    plugin_key: "sqlite",
    provenance: "platform_bundled",
    settings: [
      { key: "database.sqlite.enabled", label: "Enabled", value: "true", value_type: "boolean" },
      {
        key: "database.sqlite.path",
        label: "Library file",
        value: "library.db",
        value_type: "string",
      },
    ],
  },
];

/**
 * The S3 destination's guided setup: pick a bucket and region, paste a key
 * that may create buckets, and it fills in the rest.
 */
const S3_SETUP = {
  provider: "aws",
  grants: ["api_token"],
  token_url: "https://console.aws.amazon.com/iam/home#/security_credentials",
  token_permissions: ["s3:CreateBucket", "iam:CreateAccessKey"],
  inputs: ["bucket", "region"],
  outputs: ["bucket", "region", "secret_access_key"],
  deprovision: true,
};

/**
 * What the collector holds for a sent diagnostics report.
 *
 * @param id - The report id.
 * @returns The lookup answer.
 */
function reportLookup(id: string) {
  const sent = NOW_MS - 2 * DAY * 60_000;
  return {
    report_id: id,
    received_at_unix_ms: sent + 2000,
    report: {
      version: "0.4.0",
      trigger: "error_burst",
      os: "linux",
      arch: "x86_64",
      distro: "Debian 13",
      events: [
        {
          ts_unix_ms: sent - 4000,
          level: "WARN",
          target: "bookclerk_library::acquire",
          message: "store answered 503, retrying",
          fields: [{ name: "attempt", value: "2" }],
        },
        {
          ts_unix_ms: sent - 1000,
          level: "ERROR",
          target: "bookclerk_library::acquire",
          message: "acquire failed",
          fields: [{ name: "error_kind", value: "store_unavailable" }],
        },
      ],
    },
    issues: [
      {
        number: 1042,
        title: "Acquire gives up while the store is briefly unavailable",
        state: "open",
        url: "https://github.com/example/bookclerk/issues/1042",
      },
    ],
    fix: null,
  };
}

/** The storefront's network request, which nobody approved yet. */
const ECHO_CONSENT = {
  plugin_id: "echo",
  plugin_key: folderKey("echo"),
  provenance: "local_development",
  runtime: "workerd",
  request: {
    pluginKey: folderKey("echo"),
    pluginId: "echo",
    entrypoints: ["catalog", "library", "download"],
    scopes: [
      "activity.progress:read",
      "activity.progress.identity:read",
      "library.downloads:read",
      "plugins.echo_price_dropped:write",
    ],
    jobs: ["scan"],
    networkMode: "domains",
    domains: ["api.echo.example", "cdn.echo.example"],
    manifestDomains: ["api.echo.example", "cdn.echo.example"],
    operatorAddedDomains: [],
    operatorDeniedDomains: [],
    tcp: [],
    operatorAddedTcp: [],
    operatorDeniedTcp: [],
    addressCidrs: [],
    operatorAddedCidrs: [],
    operatorDeniedCidrs: [],
    allowUndeclaredPublicRedirects: false,
    grantRevision: "r1",
    authorityRevision: "a1",
    bindings: [],
    compatibilityFlags: [],
    approvedAt: "",
  },
  scopes: [
    {
      scope: "activity.progress:read",
      sentence: "Know which books are started, finished or shelved, and how far along they are",
      sensitive: true,
      required: false,
      reasons: ["Keeps your place in the Echo app."],
      events: ["progress_updated"],
    },
    {
      scope: "activity.progress.identity:read",
      sentence: "See which patron it was",
      sensitive: true,
      required: false,
      extends: "activity.progress:read",
      reasons: ["Finds your Echo shelf."],
      events: ["progress_updated"],
    },
    {
      scope: "library.downloads:read",
      sentence: "Know which books are downloaded or uploaded, and when",
      sensitive: false,
      required: true,
      reasons: ["Tells Echo which books you have."],
      events: ["book_acquired"],
    },
    {
      scope: "plugins.echo_price_dropped:write",
      sentence: "Send `echo_price_dropped` events, which other plugins can receive",
      sensitive: false,
      required: false,
      reasons: [],
      events: ["echo_price_dropped"],
    },
  ],
  covered: false,
  summary: ["Reach api.echo.example and cdn.echo.example", "Run a library scan job"],
  existing: null,
  pending: null,
  brand: { name: "Echo Books", bg: "#2f5d50", fg: "#ffffff", accent: "#7fc8a9", logo: null },
  limits: {
    cpu_ms: 50,
    subrequests: 50,
    max_cpu_ms: 30_000,
    max_subrequests: 1000,
    disk_mib: 64,
    max_disk_mib: 1024,
    memory_mib: 128,
    max_memory_mib: 1024,
    cpu_cores: 0.5,
    max_cpu_cores: 4,
    extra_processes: 0,
    max_extra_processes: 4,
    known_bindings: [],
  },
  host_user_agent: "Bookclerk/0.4.0",
  setting_destinations: [],
};

/** What each plugin already allowed may reach, and its own colours when it has them. */
const ALLOWED: Record<
  string,
  { name: string; domains: string[]; bg?: string; fg?: string; accent?: string }
> = {
  s3: { name: "S3 output", domains: ["s3.eu-central-1.amazonaws.com"] },
  local: { name: "Local output", domains: [] },
  libro: {
    name: "Libro.fm",
    domains: ["libro.fm", "cdn.libro.fm"],
    bg: "#1F4E3D",
    fg: "#F4F1EA",
    accent: "#2F6B53",
  },
  email: { name: "Email", domains: [] },
  sqlite: { name: "SQLite", domains: [] },
};

/**
 * A work's stored copies: one a branch sent, one made from it, and one the
 * library downloaded itself.
 *
 * @param id - The work.
 * @returns The answer of `GET /api/library/works/{id}/copies`.
 */
function workCopies(id: string) {
  const supplied_by = {
    node_id: "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c",
    branch_name: "Den PC",
    user_id: 4,
    person_name: "Riley",
  };
  const copy = {
    edition_id: "2f6d1c9b-8a7e-4d3c-9b1a-5e4f3d2c1b0a",
    destination: "local",
    format: "m4b",
    quality: "original",
    language: null,
    storage_key: "Library/Book/Book.m4b",
    source_store: "audible",
    bitrate_kbps: 125,
    written_at: "2026-05-02T09:00:00Z",
    supplied_by,
  };
  return {
    work_id: id,
    copies: [
      copy,
      {
        ...copy,
        format: "mp3",
        quality: "64k",
        storage_key: "Library/Book/Book (64k).mp3",
        bitrate_kbps: 64,
      },
      { ...copy, destination: "s3", supplied_by: null },
    ],
  };
}

/**
 * What a plugin may do: only the storefront still waits for an answer.
 *
 * @param id - The plugin.
 * @returns Its consent.
 */
function pluginConsent(id: string) {
  const allowed = ALLOWED[id];
  if (!allowed) return { ...ECHO_CONSENT, plugin_id: id, plugin_key: folderKey(id) };
  const { name, domains, bg = null, fg = null, accent = null } = allowed;
  const request = {
    ...ECHO_CONSENT.request,
    pluginKey: folderKey(id),
    pluginId: id,
    networkMode: domains.length > 0 ? "domains" : "deny",
    domains,
    manifestDomains: domains,
  };
  return {
    ...ECHO_CONSENT,
    plugin_id: id,
    plugin_key: folderKey(id),
    request,
    existing: { ...request, approvedAt: "2025-11-03T12:00:00Z" },
    covered: true,
    brand: { name, bg, fg, accent, logo: null },
  };
}

/**
 * A stand-in for the authenticator QR code: a fixed pattern of squares in
 * a QR code's shape (it encodes nothing).
 */
const QR_SVG = (() => {
  const cells: string[] = [];
  for (let y = 0; y < 25; y++)
    for (let x = 0; x < 25; x++) {
      const finder = (x < 7 || x > 17) && y < 7 ? true : x < 7 && y > 17;
      const on = finder
        ? !(x % 6 && y % 6) || (x % 18 >= 2 && x % 18 <= 4 && y % 18 >= 2 && y % 18 <= 4)
        : (x * 7 + y * 13 + x * y) % 3 === 0;
      if (on) cells.push(`M${x} ${y}h1v1h-1z`);
    }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="-2 -2 29 29"><rect x="-2" y="-2" width="29" height="29" fill="#fff"/><path d="${cells.join("")}" fill="#000"/></svg>`;
})();

/**
 * A sample book as a row of `GET /api/library/works`.
 *
 * @param b - The book.
 * @param format - The only format the row tells of; none for every one.
 * @returns Its work summary.
 */
function workSummary(b: Book, format: string | null = null): Record<string, unknown> {
  const waiting = b.status === "not_acquired" || b.status === "error";
  const listening = LISTENING[b.id];
  const heard = isHeard(b, format);
  return {
    id: b.id,
    kind: "book",
    title: b.title,
    authors: b.authors,
    series: b.series ?? null,
    series_position: b.position ?? null,
    cover_edition_id: b.edition,
    formats: formatsOf(b).all,
    held_formats: formatsOf(b).held,
    acquire_status: b.status,
    edition_count: 1,
    holding_count: b.status === "acquired" ? 1 : 0,
    acquirable_editions: waiting ? (format ? 1 : formatsOf(b).held.length) : 0,
    added_at: ago(b.boughtDaysAgo * DAY),
    length_minutes: heard ? b.minutes : null,
    purchased_at: ago(b.boughtDaysAgo * DAY),
    narrators: formatsOf(b).held.includes("audiobook") ? b.narrators.split(", ") : [],
    stores: [b.store],
    ...(listening && (formatsOf(b).held.includes("audiobook") || listening.is_finished)
      ? { listening }
      : {}),
    ...(MATCHES[b.id] === undefined ? {} : { taste_match: MATCHES[b.id] }),
  };
}

/** How well the sample books match the owner's taste; a missing one is not known. */
const MATCHES: Record<string, number> = {
  "w-dracula": 91,
  "w-frankenstein": 94,
  "w-time": 88,
  "w-war": 83,
  "w-sherlock": 77,
  "w-treasure": 64,
  "w-moby": 58,
  "w-alice": 31,
};

/**
 * The average match of a series' or person's sample books, as the server
 * gives it: none below two known ones.
 *
 * @param matches - Each book's match, where it is known.
 * @returns The field to add to the answer.
 */
function averageMatch(matches: readonly (number | undefined)[]): { taste_match?: number } {
  const known = matches.filter((m) => m !== undefined);
  if (known.length < 2) return {};
  return { taste_match: Math.round(known.reduce((sum, m) => sum + m, 0) / known.length) };
}

/** Where the owner is in the books they started; the operator listens to none. */
const LISTENING: Record<
  string,
  { is_finished: boolean; is_started: boolean; position_ms?: number; duration_ms?: number }
> = {
  "w-dracula": {
    is_finished: false,
    is_started: true,
    position_ms: 23_713_200,
    duration_ms: 56_460_000,
  },
  "w-pride": {
    is_finished: false,
    is_started: true,
    position_ms: 33_936_000,
    duration_ms: 42_420_000,
  },
  "w-hound": { is_finished: true, is_started: true },
};

/** A sample book's genres, as the vocabulary's concepts. */
const GENRES = [
  { id: "fantasy", value: "Fantasy", group: "genre", works: ["w-alice"] },
  {
    id: "literary-fiction",
    value: "Literary Fiction",
    group: "genre",
    works: ["w-moby", "w-pride", "w-treasure"],
  },
  {
    id: "mystery",
    value: "Mystery",
    group: "genre",
    works: ["w-hound", "w-sherlock"],
  },
  {
    id: "science-fiction",
    value: "Science Fiction",
    group: "genre",
    works: ["w-frankenstein", "w-time", "w-war"],
  },
  {
    id: "time-travel",
    value: "Time Travel",
    group: "genre",
    parent: "science-fiction",
    works: ["w-time"],
  },
  { id: "classics", value: "Classics", group: "form", works: BOOKS.map((b) => b.id) },
];

/** Each filter's values of a sample book, as `filters` of the works list names them. */
const FACETS: Record<string, (b: Book) => string[]> = {
  status: (b) => [b.status],
  format: (b) => formatsOf(b).held,
  genre: (b) => GENRES.filter((g) => g.works.includes(b.id)).map((g) => g.id),
  author: (b) => [b.authors],
  narrator: (b) => b.narrators.split(", "),
  series: (b) => [b.series ?? ""],
  source: (b) => [folderKey(b.store)],
  publisher: () => ["Quill & Ink Audio"],
  library_tag: () => ["Classics"],
  collection: () => [],
  tag: () => [],
  match: (b) => ["60", "80"].filter((floor) => (MATCHES[b.id] ?? -1) >= Number(floor)),
  progress: (b) => {
    const at = LISTENING[b.id];
    const stage = at?.position_ms ? "listening" : at?.is_finished ? "finished" : "not_started";
    return stage === "finished" ? [stage] : [stage, "not_finished"];
  },
};

/**
 * The works list or one filter's values, answering the query as the daemon
 * does: filters, a search of titles and authors, and the order.
 *
 * @param pathname - Request path.
 * @param search - The request's query string.
 * @returns The answer, or undefined for another path.
 */
function libraryAnswer(pathname: string, search: string): Answer | undefined {
  const params = new URLSearchParams(search);
  const facet = /^\/api\/library\/works\/facets\/([a-z_]+)$/.exec(pathname)?.[1];
  if (facet) {
    if (facet === "genre") {
      return {
        json: { values: GENRES.map(({ works, ...genre }) => ({ ...genre, works: works.length })) },
      };
    }
    const counts = new Map<string, number>();
    for (const value of BOOKS.flatMap((b) => FACETS[facet]?.(b) ?? [])) {
      if (value) counts.set(value, (counts.get(value) ?? 0) + 1);
    }
    const values = [...counts].map(([value, works]) => ({
      value,
      works,
      ...(facet === "source" && { store: value.slice(value.lastIndexOf("/") + 1) }),
    }));
    return { json: { values: values.sort((a, b) => (a.value < b.value ? -1 : 1)) } };
  }
  if (pathname !== "/api/library/works") return undefined;
  const filters = JSON.parse(params.get("filters") ?? "{}") as Record<string, string[]>;
  const q = params.get("q")?.toLowerCase();
  const format = params.get("format");
  const found = BOOKS.filter(
    (b) =>
      Object.entries(filters).every(([name, wanted]) =>
        FACETS[name]?.(b).some((value) => wanted.includes(value)),
      ) &&
      (!format || formatsOf(b).held.includes(format)) &&
      (!q || `${b.title} ${b.authors}`.toLowerCase().includes(q)),
  );
  if (params.get("sort") === "for_you") {
    found.sort((a, b) => (MATCHES[b.id] ?? -1) - (MATCHES[a.id] ?? -1));
  }
  if (params.get("sort") === "added") found.sort((a, b) => a.boughtDaysAgo - b.boughtDaysAgo);
  return {
    json: {
      works: found.map((b) => workSummary(b, format)),
      next_cursor: null,
      ...(q ? {} : { total: found.length }),
    },
  };
}

/** Answers by `METHOD /path` for one viewer. */
export type Routes = Record<string, (body: unknown) => Answer>;

/**
 * Answers every signed-in viewer gets.
 *
 * @param viewer - Owner or operator.
 * @returns The routes.
 */
/** The trace the sample Observability page opens. */
export const SAMPLE_TRACE = "4bf92f3577b34da6a3ce929d0e0e4736";

/**
 * A time some milliseconds before NOW, as the observability store writes
 * times (RFC 3339 with nanoseconds).
 *
 * @param ms - Milliseconds before NOW.
 * @returns The time.
 */
function storeTime(ms: number): string {
  return new Date(NOW_MS - ms).toISOString().replace("Z", "000000Z");
}

/**
 * The store's answer to one Observability page query: per-bucket values
 * for a chart (the query names `AS bucket`), else the newest records of
 * the table it reads.
 *
 * @param body - The request body.
 * @returns The answer.
 */
function observabilityAnswer(body: unknown): Answer {
  const request = (body ?? {}) as { sql?: string; start?: string };
  const sql = request.sql ?? "";
  const reply = (columns: string[], rows: unknown[][]) => ({
    json: { store: "store", columns, rows, truncated: false, partial: [] },
  });
  if (sql.includes("AS bucket")) {
    const start = Date.parse(request.start ?? "") || NOW_MS - 3_600_000;
    const width = /INTERVAL '(\d+) (second|minute|hour)/.exec(sql);
    const unit =
      { second: 1000, minute: 60_000, hour: 3_600_000 }[width?.[2] ?? "minute"] ?? 60_000;
    const step = Number(width?.[1] ?? 1) * unit;
    const series = sql.includes("bookclerk.invocations")
      ? ["ok", "exception"]
      : sql.includes("http.server")
        ? ["2xx", "4xx"]
        : sql.includes("duration")
          ? ["job", "request", "plugin call"]
          : sql.includes("dropped")
            ? []
            : sql.includes("FROM data_points")
              ? [folderKey("libro"), folderKey("chirp")]
              : ["INFO", "WARN", "ERROR"];
    const timed = sql.includes("AS added_calls");
    const rows: unknown[][] = [];
    let i = 0;
    for (let at = Math.ceil(start / step) * step; at < NOW_MS; at += step, i += 1) {
      series.forEach((name, n) => {
        const wave = Math.round(10 * (1 + Math.sin(i / 4 + n)));
        const value = timed ? 40 + 30 * n + wave : Math.max(0, wave * (3 - n) - n);
        rows.push([new Date(at).toISOString(), name, value]);
      });
    }
    return reply(["bucket", "series", "value"], rows);
  }
  if (sql.includes("FROM spans")) {
    return reply(
      ["start_time", "name", "duration_ms", "status_code", "service", "plugin", "trace_id"],
      [
        [
          storeTime(4_000),
          "GET /api/library/works",
          182.4,
          "unset",
          "bookclerk",
          null,
          SAMPLE_TRACE,
        ],
        [
          storeTime(65_000),
          "job scan",
          2410.7,
          "error",
          "bookclerk",
          folderKey("libro"),
          "9c1e5b7d4e8a9c0f1a2b3c4d5e6f7a8b",
        ],
      ],
    );
  }
  if (sql.includes("FROM metrics")) {
    return reply(
      ["time", "name", "kind", "value", "count", "unit", "attributes"],
      [
        [
          storeTime(10_000),
          "bookclerk.invocations",
          "sum",
          1204,
          null,
          "",
          '{"kind":"request","outcome":"ok"}',
        ],
      ],
    );
  }
  if (sql.startsWith("SELECT DISTINCT dataset"))
    return reply(["dataset"], [["downloads"], ["plays"]]);
  if (sql.includes("FROM data_points")) {
    return reply(
      ["time", "dataset", "index1", "blob1", "blob2", "double1", "_sample_interval", "plugin"],
      [
        [storeTime(4_000), "downloads", "libro", "libro", null, 412_000_000, 1, folderKey("libro")],
        [
          storeTime(65_000),
          "downloads",
          "chirp",
          "chirp",
          null,
          288_500_000,
          4,
          folderKey("chirp"),
        ],
      ],
    );
  }
  return reply(
    ["time", "level", "body", "service", "plugin", "trace_id"],
    [
      [storeTime(4_000), "INFO", "listed 25 works", "bookclerk", null, SAMPLE_TRACE],
      [
        storeTime(65_000),
        "ERROR",
        `scan failed: plugin ${folderKey("libro")}: the store asked to sign in again`,
        "bookclerk",
        folderKey("libro"),
        "9c1e5b7d4e8a9c0f1a2b3c4d5e6f7a8b",
      ],
      [
        storeTime(70_000),
        "WARN",
        "retrying the library page after 2 s",
        "bookclerk",
        folderKey("libro"),
        null,
      ],
    ],
  );
}

/**
 * The sample trace: a web request that read the library and asked a
 * storefront plugin, with one log line, and a node that didn't answer.
 *
 * @returns The answer.
 */
function observabilityTrace(): Answer {
  const columns = [
    "start_time",
    "duration_ns",
    "trace_id",
    "span_id",
    "parent_span_id",
    "name",
    "kind",
    "status_code",
    "status_message",
    "service",
    "plugin",
    "attributes",
  ];
  const span = (
    offset: number,
    ms: number,
    id: string,
    parent: string | null,
    name: string,
    plugin: string | null,
    status = "unset",
  ) => [
    storeTime(4_000 - offset),
    ms * 1_000_000,
    SAMPLE_TRACE,
    id,
    parent,
    name,
    "internal",
    status,
    status === "error" ? "deadline exceeded" : null,
    "bookclerk",
    plugin,
    '{"http.route":"/api/library/works"}',
  ];
  return {
    json: {
      store: "store",
      spans: {
        columns,
        rows: [
          span(0, 182.4, "00f067aa0ba902b7", null, "GET /api/library/works", null),
          span(3, 41.2, "1a2b3c4d5e6f7081", "00f067aa0ba902b7", "db batch", null),
          span(
            48,
            120.5,
            "2b3c4d5e6f708192",
            "00f067aa0ba902b7",
            "plugin call libro.lookup",
            folderKey("libro"),
            "error",
          ),
          span(
            60,
            88,
            "3c4d5e6f708192a3",
            "2b3c4d5e6f708192",
            "fetch libro.fm",
            folderKey("libro"),
          ),
        ],
        truncated: false,
      },
      logs: {
        columns: ["time", "level", "body", "service", "plugin", "span_id", "trace_id"],
        rows: [
          [
            storeTime(3_880),
            "WARN",
            "lookup took longer than its deadline",
            "bookclerk",
            folderKey("libro"),
            "2b3c4d5e6f708192",
            SAMPLE_TRACE,
          ],
        ],
        truncated: false,
      },
      partial: [{ node: "node-kit", reason: "did not answer within 8 s" }],
    },
  };
}

function signedIn(viewer: "owner" | "operator"): Routes {
  const operator = viewer === "operator";
  return {
    "GET /api/auth/me": () => ({
      json: {
        authenticated: true,
        role: viewer,
        default_view: "library",
        can_acquire: true,
        acquires_books: true,
        plays_books: true,
        // Neither viewer is an elevated Owner, so pages show no elevation
        // banner; the `elevated` scenario is the one that does.
        elevated: false,
        administers_nodes: true,
        user: operator ? null : OWNER,
        second_factor: operator
          ? null
          : { required: false, totp: true, passkey_count: 1, enrolled: true },
        see_prices: true,
      },
    }),
    "GET /api/preferences": () => ({
      json: {
        default_view: "library",
        disabled_shelves: [],
        discover_sort: "score",
        discover_sort_dir: "desc",
        discover_language: "en",
        discover_excluded_sources: [],
        theme: "system",
        taste_chart: "treemap",
        show_taste_match: true,
        library_layout: "shelves",
        store_search_layout: "covers",
        discover_layout: "spotlight",
      },
    }),
    "PATCH /api/preferences": () => ({
      json: {
        default_view: "library",
        disabled_shelves: [],
        discover_sort: "score",
        discover_sort_dir: "desc",
        discover_language: "en",
        discover_excluded_sources: [],
        theme: "system",
        taste_chart: "treemap",
        show_taste_match: true,
        library_layout: "shelves",
        store_search_layout: "covers",
        discover_layout: "spotlight",
      },
    }),
    "GET /api/portal/sources": () => ({ json: { sources: SOURCES } }),
    "GET /api/discover/recommendations": () => ({
      json: {
        shelves: [
          {
            id: "for-you",
            title: "Picked for you",
            subtitle: "From what you finished lately",
            items: SUGGESTIONS.slice(0, 5).map(suggestion),
            total: SUGGESTIONS.length,
          },
          {
            id: "more-by",
            title: "More by authors you own",
            subtitle: null,
            items: SUGGESTIONS.slice(5).map((s, i) => suggestion(s, i + 5)),
          },
        ],
        shelf_kinds: [
          { id: "for-you", label: "Picked for you" },
          { id: "more-by", label: "More by authors you own" },
        ],
        state: "ready",
        computed_at: ago(30),
      },
    }),
    "GET /api/discover/shelves/for-you": () => ({
      json: {
        shelf: {
          id: "for-you",
          title: "Picked for you",
          subtitle: "From what you finished lately",
          items: SUGGESTIONS.map(suggestion),
          total: SUGGESTIONS.length,
        },
        state: "ready",
        computed_at: ago(30),
      },
    }),
    "GET /api/wishlist": () => ({
      json: [
        ...[...SUGGESTIONS.slice(1, 3), ...SUGGESTIONS.slice(5, 7)].map((s) => ({
          ...s,
          book: undefined,
        })),
        // Two wishes the library has bought since: one to play, one waiting.
        ...["w-alice", "w-sherlock"].map((id) => {
          const book = BOOKS.find((b) => b.id === id)!;
          return { ...book, key: id, book };
        }),
      ].map((s, i) => ({
        id: 100 + i,
        uuid: `00000000-0000-4000-8000-00000000010${i}`,
        title: s.title,
        authors: s.authors,
        narrators: s.narrators,
        status: "open",
        work_key: s.key,
        work_id: s.id,
        cover_path: `/api/covers/${s.key}`,
        length_minutes: s.minutes,
        language: "en",
        sources: [],
        ...storeMatch(s.key),
        identity_id: 1,
        store_editions: [{ source: "echo", product_id: `p-${s.key}` }],
        purchase_hints: [
          {
            source: "echo",
            product_id: `p-${s.key}`,
            price_cents: 1299,
            currency: "USD",
            price_label: "$12.99",
          },
        ],
        created_at: ago((i + 2) * DAY),
        updated_at: ago((i + 2) * DAY),
        // The third is on sale, and the fourth waits for a price.
        ...(i === 2
          ? {
              sale: {
                source: "echo",
                store: "Echo",
                price_cents: 499,
                currency: "USD",
                price_label: "$4.99",
                usual_label: "$12.99",
                ends_at: null,
              },
            }
          : {}),
        ...(i === 3 ? { target_price: { price_cents: 500, currency: "USD" } } : {}),
        ...(s.book
          ? {
              arrival: {
                acquire_status: s.book.status,
                ...(s.book.status === "acquired" ? { play_edition_id: s.book.edition } : {}),
                is_started: false,
              },
            }
          : {}),
      })),
    }),
    "GET /api/request-queue": () => ({
      json: SUGGESTIONS.slice(1, 4).map((s, i) => ({
        entry_key: s.id,
        work_key: s.key,
        work_id: s.id,
        title: s.title,
        authors: s.authors,
        cover_path: `/api/covers/${s.key}`,
        wish_count: 3 - i,
        ...storeMatch(s.key),
        wishers: USERS.slice(0, 3 - i).map((u) => ({
          user_id: u.id,
          display_name: u.display_name,
          login_name: u.login_name,
          operator: false,
          has_avatar: false,
          avatar_source: "initials",
        })),
        sample_uuids: [`00000000-0000-4000-8000-00000000020${i}`],
        first_requested_at: ago((10 - i) * DAY),
        last_requested_at: ago((i + 1) * DAY),
        score: 3 - i,
        taste_score: 0.8 - i * 0.1,
        reasons: ["Wished for by patrons"],
      })),
    }),
    "GET /api/library/works/meaning": () => ({
      json: { search: "ready", similar: "ready" },
    }),
    "POST /api/discover/taste/matches": (body) => ({
      json: {
        matches: ((body as { books?: { title?: string }[] } | null)?.books ?? []).map(
          (book) => LATE_MATCHES[book.title ?? ""] ?? null,
        ),
        pending: false,
      },
    }),
    "POST /api/discover/taste/radar": () => ({
      json: {
        state: "ready",
        profile_revision: "9f2c4e6a8b0d1f35",
        ranked_by: TASTE_AXES[0].id,
        axes: TASTE_AXES.map((axis, i) => ({
          id: axis.id,
          interest: axis.id,
          interest_name: i === 1 ? "Space operas" : axis.name,
          interests: 1,
          // The owner's own name for the axis, as My Taste shows it.
          name: i === 1 ? "Space operas" : axis.name,
          score: axis.score,
          position: "position" in axis ? axis.position : axis.score,
          importance_factor: i === 1 ? 1.5 : 1,
          contribution: axis.score * (0.5 + 0.5 * axis.strength) * (i === 1 ? 1.5 : 1),
          strength: axis.strength,
          share: axis.strength,
          // The book's own part of each axis, on the taste's scale: it
          // reaches past the outline where it is more of the axis.
          book_share: axis.score * 1.2,
          picked: "taste",
          confidence: axis.books / (axis.books + 2),
          books: axis.books,
          provenance: "own",
          examples: BOOKS.slice(i, i + 2).map((book) => ({
            work_id: book.id,
            title: book.title,
            evidence: ["finished", "held"],
            held: true,
          })),
        })),
      },
    }),
    "GET /api/discover/taste": () => ({
      json: {
        state: "ready",
        profile_revision: "9f2c4e6a8b0d1f35",
        built_at: ago(2 * 60),
        up_to_date: true,
        library_prior: "on",
        uses_library: false,
        axes: TASTE_AXES.map((axis, i) => ({
          id: axis.id,
          name: i === 1 ? "Space operas" : axis.name,
          profile_name: axis.name,
          renamed: i === 1,
          importance: i === 1 ? "more" : "usual",
          importance_factor: i === 1 ? 1.5 : 1,
          pull: (0.5 + 0.5 * axis.strength) * (i === 1 ? 1.5 : 1),
          strength: axis.strength,
          share: axis.strength,
          confidence: axis.books / (axis.books + 2),
          books: axis.books,
          provenance: "own",
          new: false,
          works: BOOKS.slice(i, i + 2).map((book) => ({
            work_id: book.id,
            title: book.title,
            evidence: i === 2 ? ["wished"] : ["finished", "held"],
          })),
        })),
        // Six interests or fewer: one group per interest, as the radar draws them.
        groups: TASTE_AXES.map((axis, i) => ({
          id: axis.id,
          name: i === 1 ? "Space operas" : axis.name,
          axes: [axis.id],
          share: axis.strength,
        })),
        unplaced: 1,
        excluded: [{ work_id: BOOKS[5]?.id ?? "w-x", title: BOOKS[5]?.title ?? "", evidence: [] }],
      },
    }),
    "GET /api/playback/progress": () => ({
      json: {
        items: [
          { book: BOOKS[1], position: 0.42 },
          { book: BOOKS[4], position: 0.8 },
        ].map(({ book, position }, i) => ({
          edition_id: book?.edition ?? "",
          work_id: book?.id ?? null,
          position_ms: Math.round((book?.minutes ?? 0) * 60_000 * position),
          duration_ms: (book?.minutes ?? 0) * 60_000,
          is_finished: false,
          started_at: ago((i + 3) * DAY),
          updated_at: ago(i * 60 + 20),
        })),
        next_cursor: null,
      },
    }),
    "GET /api/config/join/window": () => ({ json: { libraries: [], cards: [], books: [] } }),
    "GET /api/status": () => ({
      json: {
        accounts: 2,
        books: BOOKS.length,
        acquired: BOOKS.filter((b) => b.status === "acquired").length,
        pending: 1,
        error: 1,
        in_progress: 1,
        failed_jobs: 1,
        active_scans: 1,
        listen: "127.0.0.1:8787",
        storage_backend: "local",
        auth_enabled: true,
        events: {
          pending: 1,
          running: 1,
          suspended: 1,
          dead_letter: 1,
          acked: 1840,
          oldest_pending_age_secs: 40,
          retries_total: 3,
          suspensions_total: 0,
          dead_letters_total: 0,
          dispatch_latency_ms_avg: 12,
          handler_latency_ms_avg: 140,
        },
      },
    }),
    "GET /api/jobs": () => ({
      json: [
        {
          id: "job-3",
          kind: "acquire",
          status: "running",
          node_id: "node-main",
          detail: "62%",
          progress: "62%",
          attempt_count: 1,
          max_attempts: 3,
          created_at: ago(4),
          title_id: "B0SAMPLE02",
          book: { work_id: "wrk-frankenstein", title: "Frankenstein; or, The Modern Prometheus" },
          pdf_only: false,
          superseded: false,
        },
        {
          id: "job-4",
          kind: "acquire",
          status: "pending",
          detail: null,
          attempt_count: 0,
          max_attempts: 3,
          created_at: ago(3),
          title_id: "B0SAMPLE03",
          book: { work_id: "wrk-adventures", title: "The Adventures of Sherlock Holmes" },
          pdf_only: false,
          superseded: false,
        },
        {
          id: "job-2",
          kind: "acquire",
          status: "failed",
          detail: "Echo Books stopped answering",
          error: "Echo Books stopped answering",
          title_id: "B0SAMPLE04",
          book: { work_id: "wrk-time-machine", title: "The Time Machine" },
          pdf_only: false,
          superseded: false,
          retry: { action: "acquire", titles: ["B0SAMPLE04"], force: false, pdf_only: false },
          attempt_count: 3,
          max_attempts: 3,
          error_kind: "store_unavailable",
          created_at: ago(70),
          finished_at: ago(40),
        },
        {
          id: "job-1",
          kind: "scan",
          status: "succeeded",
          detail: "Echo Books",
          attempt_count: 1,
          max_attempts: 3,
          created_at: ago(90),
          finished_at: ago(88),
          pdf_only: false,
          superseded: false,
        },
        {
          id: "job-0",
          kind: "acquire",
          status: "succeeded",
          detail: "acquired=1 matched=0 failed=0",
          progress: "acquired=1 matched=0 failed=0",
          attempt_count: 1,
          max_attempts: 3,
          created_at: ago(1500),
          finished_at: ago(1490),
          title_id: "B0SAMPLE05",
          book: { work_id: "wrk-dracula", title: "Dracula" },
          pdf_only: false,
          superseded: false,
        },
        {
          id: "sweep-1",
          kind: "cache_sweep",
          status: "succeeded",
          detail: null,
          attempt_count: 1,
          max_attempts: 3,
          created_at: ago(120),
          finished_at: ago(120),
          pdf_only: false,
          superseded: false,
        },
      ],
    }),
    "GET /api/plugins/names": () => ({
      json: {
        names: Object.fromEntries(
          Object.entries(PLUGIN_NAMES).flatMap(([id, name]) => [
            [id, name],
            [folderKey(id), name],
          ]),
        ),
      },
    }),
    "GET /api/events/deliveries": () => ({
      json: DELIVERIES.map(([plugin, state, more]) => ({
        id: `evt-${plugin}:${folderKey(plugin)}`,
        eventId: `evt-${plugin}`,
        pluginId: folderKey(plugin),
        queueName: folderKey(plugin),
        state,
        attemptCount: 1,
        leaseGeneration: 1,
        invocationSequence: 0,
        outcome: null,
        errorMessage: null,
        runAfter: ago(1),
        updatedAt: ago(1),
        cancelRequested: false,
        resourceClass: "network",
        resumePending: false,
        hasCheckpoint: false,
        ...more,
      })),
    }),
    "GET /api/config/join/sharing": () => ({ json: { libraries: [] } }),
    "GET /api/portal/connections": () => ({
      json: {
        signing_in: [],
        connections: [
          {
            account_id: "robin@echo",
            source: "echo",
            plugin_key: folderKey("echo"),
            label: "Robin",
            connection_status: "active",
            source_enabled: true,
            scan: { enabled: true, checked_at: ago(12), title_count: 9 },
            brand: SOURCES[0]?.brand ?? null,
            pace: {
              mode: "store",
              downloads_per_day: 20,
              min_gap_seconds: 60,
              store_downloads_per_day: 20,
              store_min_gap_seconds: 60,
              downloads_last_day: 3,
              next_automatic_at: "2026-01-15T13:00:00Z",
            },
            personal_sync: {
              enabled: true,
              reads: ["position", "finished", "ratings", "review"],
              writes: ["position", "finished", "ratings", "review"],
              pulled_at: "2026-01-15T12:00:00Z",
              pushed_at: "2026-01-15T12:01:00Z",
              last_error: null,
            },
            permissions: [
              {
                permission: "device_service",
                title: "Get a device file",
                description:
                  "Some Audible books need a device file, which this outside service hands out. It would be sent a token that names your Audible sign-in, and could read your account details. It doesn't get your password and can't make other requests as you.",
                service: "AudibleCdm",
                question: "q1",
                answer: "asked",
              },
            ],
          },
          {
            account_id: "robin@libro",
            source: "libro",
            plugin_key: folderKey("libro"),
            label: null,
            connection_status: "revoked",
            source_enabled: true,
            scan: { enabled: false, checked_at: ago(9 * DAY), title_count: 4 },
            brand: SOURCES[1]?.brand ?? null,
            pace: {
              mode: "store",
              downloads_per_day: 10,
              min_gap_seconds: 120,
              downloads_last_day: 0,
            },
            permissions: [],
          },
        ],
      },
    }),
    "POST /api/observability/query": (body) => observabilityAnswer(body),
    "GET /api/library-status": () => ({
      json: {
        library: {
          nodes: 3,
          live: 2,
          drained: 0,
          branch_nodes: 1,
          cpu_budget_millicores: 4000,
          cpu_reserved_millicores: 1000,
          memory_budget_bytes: 8 * 2 ** 30,
          memory_reserved_bytes: 2 ** 30,
          running_guests: 4,
          active_jobs: 1,
          deliveries: { pending: 0, running: 1, dead_letter: 0, oldest_pending_age_secs: null },
          leases: [
            {
              name: "scheduler",
              holder: "node-main",
              token: 41,
              held: true,
              expires_at_ms: NOW_MS + 30_000,
            },
          ],
          schema: { state: "current", compatible: true, error: null },
        },
        node_id: "node-main",
        nodes: NODES,
        capabilities: NODE_CAPABILITIES,
      },
    }),
    "GET /api/auth/profile/catalog-listing": () => ({
      json: { listed: true, libraries: 1, always_listed: false },
    }),
    "GET /api/auth/passkeys": () => ({
      json: { passkeys: [{ id: 1, credential_id: "cred-1", name: "Laptop fingerprint reader" }] },
    }),
    "GET /api/auth/recovery-codes": () => ({ json: { remaining: 8 } }),
    "POST /api/auth/recovery-codes": () => ({
      json: {
        codes: [
          "7K3M-Q9TB-2XWD-HF6P",
          "M4RE-8N2V-TQ7K-ZC3J",
          "B6WN-3HXT-9PDF-K2QM",
          "Q8CJ-5VRA-T4YE-N7GH",
          "2DZK-W6MB-JX3R-8FTN",
          "H9PV-4QEC-6ZKW-R1MA",
          "V3TX-7JGN-2BHR-QD5K",
          "E5FM-1WKQ-8ACZ-T6VJ",
          "N2RB-9DXH-5MWT-G3PE",
          "Z7QA-6KVF-3NJC-W8HB",
        ],
      },
    }),
    "GET /api/auth/oidc/identities": () => ({ json: { identities: [] } }),
    "GET /api/auth/oidc/providers": () => ({ json: { enabled: false, providers: [] } }),
    "GET /api/config/master-key": () => ({
      json: {
        store: "keychain",
        recovery_copy: "saved",
        recorded_at: ago(90 * DAY),
        needs_recovery_copy: false,
        recovery_copy_needs: "nothing",
      },
    }),
    "GET /api/users": () => ({ json: { users: USERS } }),
    ...statsAnswers(
      NOW_MS,
      BOOKS.map((b) => workSummary(b)),
    ),
    "GET /api/notifications/account-mail": () => ({
      json: {
        plugin_instance_id: "email-1",
        ready: true,
        not_ready: null,
        tested_at: ago(2 * DAY),
      },
    }),
    "GET /api/notifications/account-mail/messages": () => ({
      json: {
        messages: [
          {
            mail_id: "mail-2",
            kind: "invite",
            user_id: 4,
            user_name: "Robin",
            plugin_instance_id: "email-1",
            state: "accepted",
            attempts: 1,
            reason: null,
            report: null,
            created_at: ago(DAY),
            updated_at: ago(DAY),
          },
          {
            mail_id: "mail-1",
            kind: "test",
            user_id: 1,
            user_name: "Alex",
            plugin_instance_id: "email-1",
            state: "failed",
            attempts: 5,
            reason: "unavailable: the server could not be reached",
            report: null,
            created_at: ago(3 * DAY),
            updated_at: ago(3 * DAY),
          },
        ],
        next_cursor: null,
      },
    }),
    "GET /api/notifications/deliveries": () => ({
      json: {
        deliveries: [
          {
            id: "delivery-1",
            notification_id: "note-1",
            notification_type: "scan_failed",
            destination_id: "destination-1",
            plugin_instance_id: "email-1",
            title: "A scan failed",
            state: "accepted",
            attempts: 1,
            reason: "1 of 2 recipients did not get it",
            report: null,
            recipients: [
              { label: "a***@example.org", state: "accepted", code: null, report: null },
              { label: "b***@example.org", state: "rejected", code: "550 5.1.1", report: null },
            ],
            created_at: ago(DAY),
            updated_at: ago(DAY),
          },
        ],
        next_cursor: null,
      },
    }),
    "GET /api/notifications/catalog": () => ({
      json: {
        types: [],
        notifiers: [
          {
            plugin_instance_id: "email-1",
            plugin_key: "plugin:email",
            name: "Email",
            channel: true,
            personal: true,
            address_fields: [
              { key: "email", label: "Email address", required: true, secret: false },
            ],
            account_mail: true,
            delivery_reports: [],
          },
        ],
      },
    }),
    "GET /api/auth/sessions": () => ({ json: { sessions: SESSIONS } }),
    "GET /api/sharing": () => ({
      json: {
        places: { library: true, me: true },
        stats: { library: true, me: true },
        reviews: { library: true, me: true },
      },
    }),
    "GET /api/users/default-controls": () => ({
      json: {
        controls: {
          link_accounts: true,
          download: false,
          edit_metadata: false,
          upload: true,
          request_books: true,
          see_prices: true,
        },
      },
    }),
    "GET /api/users/default-scope": () => ({
      json: { scope: { rules: [] }, version: "0123456789abcdef0123456789abcdef" },
    }),
    "GET /api/library/collections": () => ({
      json: { collections: [{ name: "Classics", prefixes: ["Classics/"] }] },
    }),
    "GET /api/users/default-admin-controls": () => ({
      json: {
        controls: {
          manage_members: true,
          set_patron_limits: true,
          library_scan: true,
          run_jobs: true,
          fix_catalog: true,
          invite_branches: false,
          approve_requests: true,
        },
      },
    }),
    "GET /api/auth/oidc/config": () => ({
      json: {
        enabled: false,
        allowed_email_domains: [],
        public_origin: "https://books.example.org",
        issuer_url: "https://books.example.org",
        detected_origin: "https://books.example.org",
        discovery_url: "https://books.example.org/.well-known/openid-configuration",
        authorization_endpoint: "https://books.example.org/oauth/authorize",
        token_endpoint: "https://books.example.org/oauth/token",
        userinfo_endpoint: "https://books.example.org/oauth/userinfo",
        revocation_endpoint: "https://books.example.org/oauth/revoke",
        callback_url: "https://books.example.org/api/auth/oidc/callback",
        providers: [
          {
            id: "google",
            name: "Google",
            preset: "google",
            issuer: null,
            client_id: "bookclerk-web",
            scopes: ["openid", "profile", "email"],
            provision: "invite_only",
            default_role: "member",
            role_claim: "groups",
            role_map: {},
            link_by_email: true,
            allowed_email_domains: [],
            allowed_emails: [],
            allowed_subjects: [],
            apple_team_id: null,
            apple_key_id: null,
            has_client_secret: true,
            has_apple_private_key: false,
            secret_source: "store",
          },
        ],
      },
    }),
    "GET /api/auth/mfa-policy": () => ({ json: { require_second_factor: false } }),
    "GET /api/auth/recovery-policy": () => ({
      json: { member_delay_days: 3, administrator_delay_days: 7 },
    }),
    // One Member is recovering without a second factor.
    "GET /api/users/recoveries": () => ({
      json: {
        recoveries: [
          {
            user_id: 3,
            display_name: "Robin",
            role: "member",
            email: "robin@example.com",
            started_at: ago(26 * 60),
            completes_at: ago(-(46 * 60)),
            actionable: true,
          },
        ],
        next_after: null,
      },
    }),
    "GET /api/auth/oidc/clients": () => ({
      json: {
        clients: [
          {
            client_id: "audiobookshelf",
            name: "Audiobookshelf",
            redirect_uris: ["https://abs.example.org/auth/openid/callback"],
            confidential: true,
            issue_refresh_token: true,
            allowed_scopes: ["openid", "profile", "email"],
            has_secret: true,
            enabled: true,
            plugin_id: "audiobookshelf",
          },
        ],
      },
    }),
    // Kit Patron's own page.
    "GET /api/users/3/controls": () => ({
      json: {
        user_id: 3,
        defaults: {
          link_accounts: true,
          download: false,
          edit_metadata: false,
          upload: true,
          request_books: true,
          see_prices: true,
        },
        overrides: { download: true },
        effective: {
          link_accounts: true,
          download: true,
          edit_metadata: false,
          upload: true,
          request_books: true,
          see_prices: true,
        },
        applies: true,
        follows_default: true,
      },
    }),
    "GET /api/users/3/scope": () => ({
      json: {
        user_id: 3,
        scope: { rules: [{ effect: "exclude", field: "genre", value: "Horror" }] },
        own: true,
        applies: true,
        version: "0123456789abcdef0123456789abcdef",
      },
    }),
    "POST /api/users": () => ({
      json: {
        ok: true,
        user: {
          id: 4,
          role: "member",
          status: "active",
          display_name: "Ana Reader",
          login_name: "ana",
          email: null,
          has_password: false,
          email_verified: false,
        },
        claim_ticket: "sample-ticket",
        invite_url: "https://books.example.org/invite?ticket=sample-ticket",
        invite_emailed: false,
      },
    }),
    "GET /api/config/nodes": () => ({
      json: { node_id: "node-main", nodes: NODES, capabilities: NODE_CAPABILITIES },
    }),
    "GET /api/config/clerk": () => ({
      json: { cards: [], default_clerk_name: "Living room server" },
    }),
    "GET /api/config/library-consents": () => ({ json: { libraries: [], consents: [] } }),
    ...themeListAnswers(null),
    "GET /api/config/branches": () => ({
      json: {
        library_name: "Robin's library",
        origin: "https://books.example.org",
        transport: "websocket",
        enrollment: true,
        spki_fingerprint: null,
        library_key: "6kpsY-KcUgq-9VB7Ey7F-ZVHdq6-vnuSQh7qaRRG0iw",
        branches: [
          {
            node_id: "node-kit",
            created_at: ago(30 * DAY),
            owner_user_id: 3,
            owner_name: "Kit Patron",
            joined: true,
            live: true,
            last_heard_at: ago(0),
            share_books: true,
            include_branches: false,
            acquire_members_books: false,
            titles: { shared: 4, delivered: 2, detached: 0 },
          },
          {
            node_id: "node-sam",
            created_at: ago(60 * DAY),
            owner_user_id: 2,
            owner_name: "Sam Shelver",
            joined: true,
            live: false,
            last_heard_at: ago(3 * DAY),
            share_books: true,
            include_branches: false,
            acquire_members_books: false,
            titles: { shared: 3, delivered: 0, detached: 0 },
          },
        ],
      },
    }),
    "GET /api/config/shared-branches": () => ({
      json: { node_id: "node-main", nodes: NODES.filter((n) => n.kind === "shared") },
    }),
    "GET /api/config/join": () => ({
      json: {
        fresh: false,
        has_owner: true,
        shared_branch_eligible: true,
        shared_branch_problem: null,
        default_branch_name: "Living room server",
        links: [],
      },
    }),
    "POST /api/discover/purchase-hints": (body) => ({
      json: hintsFor((body as { title?: string } | null)?.title ?? ""),
    }),
    "POST /api/discover/price-history": (body) => ({
      json: priceHistoryFor((body as { title?: string } | null)?.title ?? ""),
    }),
    "POST /api/discover/purchase-hints/batch": (body) => ({
      json: { results: queries(body).map(hintsFor) },
    }),
    "POST /api/discover/title-meta/batch": (body) => {
      const titles = queries(body);
      return { json: { results: titles.map(metaFor), incomplete: titles.map(() => false) } };
    },
    // The Hound is rated in three places, every other title at one store.
    "POST /api/discover/title-ratings": (body) => {
      const title = (body as { title?: string } | null)?.title ?? "";
      const held = title === "The Hound of the Baskervilles";
      return {
        json: {
          sources: [
            {
              source: "audible",
              name: "Audible",
              overall: 4.6,
              performance: 4.7,
              story: 4.5,
              rating_count: 12840,
              review_count: 932,
            },
            ...(held
              ? [
                  { source: "libro", name: "Libro.fm", overall: 4.8, rating_count: 214 },
                  {
                    source: "openlibrary",
                    name: "Open Library",
                    overall: 4.1,
                    rating_count: 3051,
                  },
                ]
              : []),
          ],
        },
      };
    },
    "POST /api/discover/title-reviews": () => ({
      json: {
        asin: HOUND_ASIN,
        reviews: STORE_REVIEWS,
        page: 1,
        page_size: 20,
        has_more: false,
        sort_by: "MostHelpful",
      },
    }),
    // Every title has a sample: a held book's own, else a store's, so the
    // details show the sample control.
    "POST /api/discover/title-sample": (body) => {
      const edition = (body as { edition_id?: string | null } | null)?.edition_id;
      return {
        json: edition
          ? { edition_sample_path: `/api/library/editions/${edition}/sample` }
          : { sample_path: "/api/samples/c2FtcGxl.dmlzdWFs" },
      };
    },
    "GET /api/diagnostics/reports": () => ({ json: { reports: [] } }),
    "GET /api/playback/queue": () => ({
      json: { works: [BOOKS[4], BOOKS[3]].flatMap((b) => (b ? [workSummary(b)] : [])) },
    }),
    "PUT /api/playback/queue": (body) => {
      const { works } = body as { works: string[] };
      const books = works.flatMap((id) => BOOKS.filter((b) => workSummary(b).id === id));
      return { json: { works: books.map((b) => workSummary(b)) } };
    },
    "POST /api/playback/sessions": (body) => {
      const id = (body as { edition_id?: string } | null)?.edition_id ?? "";
      const m = manifest(id);
      return {
        json: {
          session_id: "play-1",
          edition_id: id,
          work_id: m.work_id,
          position_ms: m.progress?.position_ms ?? 0,
          duration_ms: m.duration_ms,
          tracks: m.tracks,
          idle_secs: 300,
          language: m.language,
          languages: m.languages,
        },
      };
    },
    "GET /api/config/node-invites": () => ({
      json: {
        links: [
          {
            link_id: "inv-1",
            for_user_id: 2,
            label: "Sam's desktop",
            created_by: "Robin Reader",
            created_at: ago(60),
            expires_at: "2026-01-16T11:00:00Z",
            state: "open",
          },
        ],
        step_up: ["totp", "passkey"],
      },
    }),
    "GET /api/auth/branch-consent": () => ({
      json: {
        library_name: "Robin's library",
        branch_name: "Sam's desktop",
        redirect_origin: "https://sam-desktop.example.org",
        redirect_loopback: false,
        branch_step_up: ["totp", "passkey"],
        enrollment: true,
        user: { id: 1, display_name: "Robin Reader" },
        connection: {
          choice: true,
          default: "branch",
          shared_branch_available: true,
          step_up: ["passkey", "totp"],
        },
        connections: [
          { source: "echo", account_id: "robin@echo", label: "Robin", travels: true },
          { source: "libro", account_id: "robin@libro", label: null, travels: false },
        ],
      },
    }),
    "POST /api/config/join/callback": () => ({
      json: {
        library: {
          library_id: "lib-ana",
          owner_origin: "https://ana.example.net",
          node_id: "node-main",
          pinned: true,
          state: "joined",
          enrolled_at: ago(0),
          share_books: true,
          include_branches: false,
          work_for_members: false,
          keep_member_copies: false,
          list_members_books: true,
          keep_copies: false,
          running: true,
        },
        library_name: "Ana's library",
        running: true,
        connections: { offered: 2, added: 2, already_here: 0, taken: 0, failed: 0 },
        replaced_card: null,
      },
    }),
    "POST /api/config/clerk/callback": () => ({
      json: {
        card: {
          library_id: "lib-ana",
          origin: "https://ana.example.net",
          library_name: "Ana's library",
          pinned: true,
          display_name: "Robin",
          clerk_name: "Living room server",
          state: "signed_in",
          signed_in_at: ago(0),
        },
        left_branch: null,
      },
    }),
    "GET /api/auth/player-passwords": () => ({
      json: {
        passwords: [
          {
            id: "pp-1",
            label: "Car stereo app",
            created_at: ago(20 * DAY),
            last_used_at: ago(DAY),
          },
        ],
      },
    }),
    "GET /api/auth/player-consent": () => ({
      json: { app_name: "Shelf Player", display_name: "Robin Reader" },
    }),
    "GET /api/auth/clerk-consent": () => ({
      json: {
        library_name: "Robin's library",
        clerk_name: "Bookclerk on iPhone",
        redirect_origin: "https://clerk.example.org",
        user: { id: 1, display_name: "Robin Reader" },
        scope: "member",
      },
    }),
    "GET /api/me/linked-libraries": () => ({ json: { libraries: [] } }),
    "GET /api/me/connected-services": () => ({
      json: { offers: [], accounts: [], changes: [] },
    }),
    "GET /api/plugins/link-codes": () => ({ json: { offers: [] } }),
    "GET /api/me/notifications/inbox": () => ({ json: { entries: [], unread: 0 } }),
    "POST /api/me/connected-services/pending": () => ({
      json: {
        plugin_key: "platform:bookclerk/discord-bot",
        plugin_name: "Discord bot",
        label: "@robin on Discord",
        display_name: "Robin Reader",
      },
    }),
    "POST /api/me/linked-libraries/callback": () => ({
      json: {
        library_id: "lib-ana",
        name: "ana.example.net",
        state: "linked",
        display_name: "Robin",
        linked_at: ago(0),
      },
    }),
    "GET /api/discover/search": () => ({
      json: {
        items: STORE_RESULTS.map(storeHit),
        page_size: 24,
        has_more: false,
        next_cursor: null,
        sort: "relevance",
      },
    }),
    "GET /api/settings": () => ({
      json: {
        settings: {
          "daemon.auth.enabled": "true",
          "daemon.listen": "127.0.0.1:8787,[::1]:8787",
          "library.auto_acquire": "false",
          "library.upgrade_quality": "true",
          "library.upgrade_daily_limit": "2",
          "media.isolation": "required",
          "plugins.isolation": "required",
          "plugins.jail.extra_processes": "2",
          "plugins.jail.memory_mib": "",
          "output.format": "enriched_m4b",
          "output.naming_profile": "audiobookshelf",
          "output.folder_template": "",
          "output.file_template": "",
          "output.cover_size": "native",
          "output.chapter_json": "off",
          "output.fixup_metadata": "true",
          "output.download_cover": "true",
          "output.download_pdf": "true",
          "output.create_cue": "false",
          "output.save_metadata_json": "false",
          "output.multi_destination": "sync_missing",
          "output.missing_files": "mark_missing",
          "output.overwrite_existing": "false",
          "output.keep_codec_in_m4b": "false",
        },
        effective: {
          "media.isolation": "required",
          "plugins.isolation": "required",
          "daemon.listen": "127.0.0.1:8787,[::1]:8787",
          "node.id": "node-main",
          "runtime.sources.libro-default.loaded": "true",
          "runtime.integrations.email-1.loaded": "true",
        },
        plugins: PLUGINS,
        host_cpu_cores_max: 4,
        jail_cpu_cores: null,
        output_revision: 1,
        output_example: {
          folders: [
            "Jules Verne",
            "Extraordinary Voyages",
            "6 - Twenty Thousand Leagues Under the Seas",
          ],
          file: "Twenty Thousand Leagues Under the Seas [7Q2MZ4] (en).m4b",
        },
      },
    }),
  };
}

/** Answers for a visitor who has not signed in. */
const SIGNED_OUT: Routes = {
  // The daemon's signed-out answer: the same body, `authenticated` false.
  "GET /api/auth/me": () => ({
    status: 401,
    json: {
      authenticated: false,
      default_view: "discover",
      can_acquire: false,
      acquires_books: true,
      plays_books: true,
      elevated: false,
      administers_nodes: false,
      see_prices: false,
    },
  }),
  "POST /api/auth/verify-email": () => ({ json: { verified: true } }),
  // Self-service reset is on; a sample link asks for an authenticator code,
  // and the account has recovery codes left.
  "GET /api/auth/password-reset": () => ({ json: { available: true } }),
  "POST /api/auth/password-reset": () => ({ status: 202, json: { accepted: true } }),
  "POST /api/auth/password-reset/check": () => ({
    json: { second_factor: "totp", recovery_code: true, recovery_delay_days: 3 },
  }),
  "POST /api/auth/password-reset/recovery": () => ({
    status: 202,
    json: { ok: true, completes_at: ago(-(3 * DAY)) },
  }),
  "POST /api/auth/recovery/cancel": () => ({ json: { ok: true } }),
  "GET /api/auth/signin": () => ({
    json: {
      operator_token: true,
      oidc: [],
      integrations: [{ id: "echo", name: "Echo Books" }],
      require_second_factor: false,
    },
  }),
};

/** Image routes, the same for every viewer. */
const IMAGES: [RegExp, (match: RegExpExecArray) => Answer][] = [
  [/^\/api\/library\/editions\/([^/]+)\/cover$/, (m) => cover(decodeURIComponent(m[1] ?? ""))],
  [/^\/api\/covers\/([^/]+)(?:\/(?:\d+|full))?$/, (m) => cover(decodeURIComponent(m[1] ?? ""))],
  [/^\/api\/stores\/([^/]+)\/icon$/, (m) => storeIcon(decodeURIComponent(m[1] ?? ""))],
];

/**
 * The sample id of a series or person: its name as a slug.
 *
 * @param prefix - `ser` or `ctb`.
 * @param name - The name.
 * @returns An id such as `ser-sherlock-holmes`.
 */
function entityId(prefix: "ser" | "ctb", name: string): string {
  return `${prefix}-${name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/(^-|-$)/g, "")}`;
}

/**
 * The names in a comma-separated list.
 *
 * @param list - Such as "Theo Marsh, Ada Quill".
 * @returns The names.
 */
function namesIn(list: string | null | undefined): string[] {
  return (list ?? "")
    .split(",")
    .map((n) => n.trim())
    .filter(Boolean);
}

/** The store's book 2 of Sherlock Holmes, which the library lacks. */
const SIGN_OF_FOUR = {
  work_id: "w-sign",
  work_key: "sign",
  title: "The Sign of the Four",
  authors: "Arthur Conan Doyle",
  narrators: "Theo Marsh",
  series: "Sherlock Holmes",
  series_index: "2",
  score: 0,
  reasons: [],
  purchase_hints: [
    {
      source: "libro",
      product_id: "p-sign",
      price_cents: 1299,
      currency: "USD",
      price_label: "$12.99",
    },
  ],
  from_request: false,
  store_editions: [{ source: "libro", product_id: "p-sign" }],
  cover_path: "/api/covers/sign",
  length_minutes: 270,
  language: "en",
  wishers: [],
  wish_count: 0,
};

/**
 * What a sample series or person is known for, and the ones most like it.
 *
 * @param series - Whether a series is asked about.
 * @param role - What a person is compared as.
 * @returns The answer.
 */
function similarAnswer(series: boolean, role: "author" | "narrator") {
  const covers = (...editions: string[]) =>
    editions.map((edition) => ({
      work_id: `w-${edition}`,
      title: edition,
      cover_path: `/api/covers/${edition}`,
    }));
  const works = BOOKS.map((b) => b.id);
  const entity = (prefix: "ser" | "ctb", name: string) => ({ id: entityId(prefix, name), name });
  return {
    ...(series ? {} : { role }),
    known_for: {
      genres: [
        { id: "mystery", label: "Mystery", work_ids: works.slice(0, 6) },
        { id: "classics", label: "Classics", work_ids: works },
      ],
      themes: [
        { label: "a city in fog", work_ids: works.slice(5) },
        { label: "brilliant amateurs", work_ids: ["w-sign", "w-war"] },
      ],
    },
    state: "ready",
    pending: false,
    similar: series
      ? [
          {
            ...entity("ser", "Extraordinary Voyages"),
            authors: [entity("ctb", "Jules Verne")],
            books: 6,
            held: 2,
            covers: covers("voyage", "island", "moon"),
            shared: ["Classics", "Adventure"],
            taste_match: 74,
          },
          {
            ...entity("ser", "The Moonstone Papers"),
            authors: [entity("ctb", "Wilkie Collins")],
            books: 2,
            held: 0,
            covers: covers("moonstone", "white"),
            shared: ["Mystery"],
          },
        ]
      : [
          {
            ...entity("ctb", role === "narrator" ? "Iris Vale" : "Mary Shelley"),
            authors: [],
            image_path: "/api/covers/portrait",
            books: 3,
            held: 1,
            covers: covers("e-frankenstein"),
            shared: ["Classics"],
            taste_match: 90,
          },
          {
            ...entity("ctb", role === "narrator" ? "Ada Quill" : "Jules Verne"),
            authors: [],
            books: 1,
            held: 0,
            covers: covers("voyage"),
            shared: [],
          },
        ],
  };
}

/**
 * The series and people pages of the sample library.
 *
 * @param pathname - Request path.
 * @returns The answer, or undefined for another path.
 */
function entityAnswer(pathname: string): Answer | undefined {
  const names = /^\/api\/works\/([^/]+)\/entities$/.exec(pathname);
  if (names) {
    const id = decodeURIComponent(names[1] ?? "");
    const book = BOOKS.find((b) => b.id === id);
    const s = SUGGESTIONS.find((x) => x.id === id);
    const link = (prefix: "ser" | "ctb") => (name: string) => ({
      id: entityId(prefix, name),
      name,
    });
    return {
      json: {
        series: book?.series ? [link("ser")(book.series)] : [],
        authors: namesIn(book?.authors ?? s?.authors).map(link("ctb")),
        narrators: namesIn(book?.narrators ?? s?.narrators).map(link("ctb")),
      },
    };
  }
  const similar = /^\/api\/(series|contributors)\/([^/]+)\/similar$/.exec(pathname);
  if (similar) {
    const reads = BOOKS.some((b) =>
      namesIn(b.narrators).some((n) => entityId("ctb", n) === similar[2]),
    );
    return { json: similarAnswer(similar[1] === "series", reads ? "narrator" : "author") };
  }
  const browse = /^\/api\/library\/(series|authors|narrators)$/.exec(pathname);
  if (browse) {
    const kind = browse[1];
    const groups = new Map<string, Book[]>();
    for (const b of BOOKS) {
      const keys =
        kind === "series"
          ? b.series
            ? [b.series]
            : []
          : namesIn(kind === "authors" ? b.authors : b.narrators);
      for (const k of keys) groups.set(k, [...(groups.get(k) ?? []), b]);
    }
    const items = [...groups.entries()]
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([name, books]) => ({
        id: entityId(kind === "series" ? "ser" : "ctb", name),
        name,
        works: books.length,
        cover_paths: books.slice(0, 3).map((b) => `/api/covers/${b.edition}`),
        ...averageMatch(books.map((b) => MATCHES[b.id])),
      }));
    return { json: { items } };
  }
  const series = /^\/api\/series\/([^/]+)$/.exec(pathname);
  if (series) {
    const id = decodeURIComponent(series[1] ?? "");
    const held = BOOKS.filter((b) => b.series && entityId("ser", b.series) === id);
    if (held.length === 0) return { status: 404, json: { error: "series not found" } };
    const entries = [
      ...held.map((b) => ({
        work_id: b.id,
        position: b.position,
        held: { ...workSummary(b), cover_path: `/api/covers/${b.edition}` },
        wished: false,
      })),
      {
        work_id: SIGN_OF_FOUR.work_id,
        position: "2",
        card: { ...SIGN_OF_FOUR, taste_match: 81 },
        wished: true,
      },
    ].sort((a, b) => Number(a.position) - Number(b.position));
    return {
      json: {
        id,
        name: held[0]!.series,
        ...averageMatch([...held.map((b) => MATCHES[b.id]), 81]),
        authors: [{ id: entityId("ctb", "Arthur Conan Doyle"), name: "Arthur Conan Doyle" }],
        narrators: [...new Set(held.flatMap((b) => namesIn(b.narrators)))].map((name) => ({
          id: entityId("ctb", name),
          name,
        })),
        store: {
          source: "libro",
          page_url: "https://libro.example/series/sherlock-holmes",
          description:
            "The consulting detective of Baker Street and his friend Dr. Watson, in four novels and fifty-six stories.",
          book_count: 9,
          filling: false,
        },
        tracks: [
          {
            key: "dramatisation:full:en",
            recording: { kind: "dramatisation", abridged: false, language: "en" },
            entries: 1,
            held: 0,
          },
          {
            key: "narration:full:en",
            recording: { kind: "narration", abridged: false, language: "en" },
            entries: entries.length,
            held: held.length,
          },
        ],
        track: "narration:full:en",
        entries,
        held: held.length,
        books: entries.length,
        missing: { total_cents: 1299, currency: "USD", source: "libro", priced: 1, unpriced: 0 },
      },
    };
  }
  const person = /^\/api\/contributors\/([^/]+)$/.exec(pathname);
  if (person) {
    const id = decodeURIComponent(person[1] ?? "");
    const credited = (list: string) => namesIn(list).some((n) => entityId("ctb", n) === id);
    const rolesIn = (b: { authors: string; narrators: string }) => [
      ...(credited(b.authors) ? ["author"] : []),
      ...(credited(b.narrators) ? ["narrator"] : []),
    ];
    const held = BOOKS.filter((b) => rolesIn(b).length > 0);
    const others = SUGGESTIONS.map((x, i) => ({ x, i })).filter(({ x }) => rolesIn(x).length > 0);
    const name = [...BOOKS, ...SUGGESTIONS]
      .flatMap((b) => [...namesIn(b.authors), ...namesIn(b.narrators)])
      .find((n) => entityId("ctb", n) === id);
    const narrator = !held.some((b) => credited(b.authors));
    if (!name) return { status: 404, json: { error: "person not found" } };
    // The stores also sell this author's books in languages the owner does
    // not read.
    const translated = id === "ctb-arthur-conan-doyle" ? TRANSLATIONS : [];
    const seriesNames = [...new Set(held.flatMap((b) => (b.series ? [b.series] : [])))];
    const all = [...held, ...others.map(({ x }) => x)];
    /** The people credited in `list` on the books this one is credited on in `as`. */
    const partners = (as: "authors" | "narrators", list: "authors" | "narrators") => {
      const counts = new Map<string, number>();
      for (const b of all.filter((x) => credited(x[as])))
        for (const n of namesIn(b[list])) counts.set(n, (counts.get(n) ?? 0) + 1);
      return [...counts.entries()]
        .filter(([n]) => n !== name)
        .map(([n, works]) => ({ id: entityId("ctb", n), name: n, works }));
    };
    const extra = id === "ctb-ada-quill" ? ADA_QUILL_WORKS : [];
    return {
      json: {
        id,
        name,
        store: { filling: false },
        about: narrator
          ? { filling: false, editable: true }
          : {
              biography: {
                text: `${name} wrote for magazines before the first of the novels found its readers, and kept both going for the rest of a long career.\n\nThe books have been read aloud since the earliest days of recording, by dozens of narrators in many languages.`,
                source: {
                  provider: "wikipedia",
                  name: "Wikipedia",
                  url: "https://en.wikipedia.example/wiki/Sample",
                  licence: "CC-BY-SA-4.0",
                },
              },
              picture: {
                image_path: `/api/covers/${held[0]?.edition ?? "sign"}`,
                source: {
                  provider: "wikipedia",
                  name: "Wikimedia Commons",
                  url: "https://commons.wikimedia.example/wiki/File:Sample.jpg",
                  credit: "A. Photographer",
                  licence: "Public domain",
                },
              },
              filling: false,
              editable: true,
            },
        held: held.map((b) => ({ ...workSummary(b), cover_path: `/api/covers/${b.edition}` })),
        series: [
          ...seriesNames.map((n) => ({
            id: entityId("ser", n),
            name: n,
            work_ids: held.filter((b) => b.series === n).map((b) => b.id),
          })),
          ...(translated.length > 0
            ? [
                {
                  id: "ser-sherlock-holmes-de",
                  name: "Sherlock Holmes auf Deutsch",
                  work_ids: ["w-de-0"],
                },
              ]
            : []),
        ],
        others: [
          ...others.map(({ x, i }) => ({ ...suggestion(x, i), taste_match: 86 - i * 3 })),
          ...translated,
          ...extra.map(({ card }) => card),
        ],
        works: [
          ...held.map((b) => ({ work_id: b.id, roles: rolesIn(b), formats: formatsOf(b).all })),
          ...others.map(({ x }) => ({
            work_id: x.id,
            roles: rolesIn(x),
            formats: ["audiobook"],
          })),
          ...translated.map((c) => ({
            work_id: c.work_id,
            roles: ["author"],
            formats: ["audiobook"],
          })),
          ...extra.map(({ card, roles, formats }) => ({ work_id: card.work_id, roles, formats })),
        ],
        other_languages: ["de", "es"].flatMap((language) => {
          const work_ids = translated.filter((c) => c.language === language).map((c) => c.work_id);
          return work_ids.length > 0 ? [{ language, work_ids }] : [];
        }),
        recordings: held.map((b) => ({
          work_id: b.id,
          recordings:
            translated.length > 0 && b.id === "w-hound"
              ? HOUND_RECORDINGS
              : [recordingCount("narration", "en", 1, true)],
        })),
        ...averageMatch([...held.map((b) => MATCHES[b.id]), ...others.map(({ i }) => 86 - i * 3)]),
        read_by: partners("authors", "narrators"),
        reads: partners("narrators", "authors"),
        genres: [],
      },
    };
  }
  return undefined;
}

/** The ASIN of the one sample book Audible sells. */
const HOUND_ASIN = "B0SAMPLE01";

/** What other patrons wrote about The Hound of the Baskervilles. */
const PATRON_REVIEWS = [
  {
    author: { user_id: 3, display_name: "Kit Patron", avatar_source: "monogram" },
    title: "Best heard after dark",
    text: "I saved the last three chapters for a foggy evening walk, and regretted it at every hedge. Theo Marsh gives Watson a dry warmth that makes the moor feel twice as cold.",
    rating_overall: 5,
    rating_performance: 5,
    rating_story: 4.5,
    written_at: ago(9 * DAY),
  },
  {
    author: { user_id: 2, display_name: "Sam Listener", avatar_source: "monogram" },
    title: null,
    text: "A slow start, then I could not stop.",
    rating_overall: 4,
    rating_performance: null,
    rating_story: null,
    written_at: ago(40 * DAY),
  },
];

/** What Audible's listeners wrote about it: prose, and one guided review. */
const STORE_REVIEWS = [
  {
    id: "r-1",
    title: "The definitive reading",
    author_name: "MoorWalker",
    body: "I have owned four recordings of this book. This is the one I keep. The pacing is patient where it needs to be, and the voices stay distinct without ever becoming cartoons. The scene on the railway platform alone is worth the price, and the ending lands exactly as it should. If you have only seen the films, start here: the book is stranger, funnier and a good deal sadder than any of them.",
    overall_rating: 5,
    performance_rating: 5,
    story_rating: 5,
    submitted_at: "2025-11-02T09:00:00Z",
  },
  {
    id: "r-2",
    title: "Would you listen again?",
    author_name: "Sherlockian",
    body: JSON.stringify([
      {
        type: "overall",
        question: "What made the experience of listening the most enjoyable?",
        answer: "Watson alone on the moor, writing his letters.",
      },
      {
        type: "narration",
        question: "Which character was your favourite?",
        answer: "Mrs. Barrymore, who says very little and means all of it.",
      },
    ]),
    overall_rating: 4,
    performance_rating: 5,
    story_rating: 4,
    submitted_at: "2025-08-19T09:00:00Z",
  },
  {
    id: "r-3",
    title: "Good, a little quiet",
    author_name: "Commuter",
    body: "Lovely in headphones, hard to hear on the train.",
    overall_rating: 3,
    performance_rating: 3,
    story_rating: 4,
    submitted_at: "2025-06-01T09:00:00Z",
  },
];

/**
 * What a book's own page reads: the stores' card of a work or a product,
 * and what other patrons wrote.
 *
 * @param pathname - Request path.
 * @returns The answer, or undefined for another path.
 */
function bookPageAnswer(pathname: string): Answer | undefined {
  const reviews = /^\/api\/works\/([^/]+)\/reviews$/.exec(pathname);
  if (reviews) {
    const written = reviews[1] === "w-hound" ? PATRON_REVIEWS : [];
    return {
      json: {
        enabled: true,
        sharing: true,
        reviews: written,
        total: written.length,
        rating: {
          // Three patrons' stars at least make a mean.
          overall: null,
          performance: null,
          story: null,
          rating_count: 0,
          performance_count: 0,
          story_count: 0,
        },
        page: 1,
        has_more: false,
      },
    };
  }
  const work = /^\/api\/works\/([^/]+)\/card$/.exec(pathname)?.[1];
  const product = /^\/api\/store-books\/[^/]+\/([^/]+)$/.exec(pathname)?.[1];
  if (!work && !product) return undefined;
  const at = SUGGESTIONS.findIndex((s) => s.id === work || `p-${s.key}` === product);
  const card =
    at >= 0
      ? suggestion(SUGGESTIONS[at]!, at)
      : work === SIGN_OF_FOUR.work_id || product === "p-sign"
        ? SIGN_OF_FOUR
        : null;
  return card
    ? { json: { held: false, recording_held: false, card } }
    : { status: 404, json: { error: "book not found" } };
}

/**
 * The sample answer to one API request.
 *
 * @param viewer - Who the page is rendered for.
 * @param method - HTTP method.
 * @param pathname - Request path.
 * @param body - The request's JSON body, if any.
 * @param scenario - A variation of the sample library the page shows.
 * @param search - The request's query string (`?role=narrator`).
 * @returns The answer, or undefined when the samples have none (the test
 *   then fails and names the request).
 */
export function answer(
  viewer: Viewer,
  method: string,
  pathname: string,
  body: unknown = null,
  scenario?: Scenario,
  search = "",
): Answer | undefined {
  answering = scenario;
  const variation: Routes | undefined = scenario ? SCENARIOS[scenario] : undefined;
  const special = variation?.[`${method} ${pathname}`];
  if (special) return special(body);
  // Every page asks for the library's look, signed in or not.
  const look = plainThemeAnswers[`${method} ${pathname}`];
  if (look) return look();
  if (method === "GET") {
    for (const [pattern, make] of IMAGES) {
      const m = pattern.exec(pathname);
      if (m) return make(m);
    }
  }
  if (viewer !== "signed-out") {
    const entity = method === "GET" ? entityAnswer(pathname) : undefined;
    if (entity) return entity;
    const bookPage = method === "GET" ? bookPageAnswer(pathname) : undefined;
    if (bookPage) return bookPage;
    const listed = method === "GET" ? libraryAnswer(pathname, search) : undefined;
    if (listed) return listed;
    const tags = /^\/api\/library\/works\/([^/]+)\/tags$/.exec(pathname);
    if (method === "GET" && tags) {
      const id = decodeURIComponent(tags[1] ?? "");
      return {
        json: {
          work_id: id,
          tags: [
            { value: "Classics", source: "admin" },
            { value: "Sea stories", source: "sidecar" },
          ],
        },
      };
    }
    const copies = /^\/api\/library\/works\/([^/]+)\/copies$/.exec(pathname);
    if (method === "GET" && copies) {
      return { json: workCopies(decodeURIComponent(copies[1] ?? "")) };
    }
    const consent = /^\/api\/plugins\/([^/]+)\/consent$/.exec(pathname);
    if (method === "GET" && consent) {
      const id = decodeURIComponent(consent[1] ?? "");
      return { json: pluginConsent(id) };
    }
    const setup = /^\/api\/config\/plugin-instances\/([^/]+)\/provisioning$/.exec(pathname);
    if (method === "GET" && setup) {
      const id = decodeURIComponent(setup[1] ?? "");
      // Only the S3 destination offers a guided setup.
      return {
        json: { plugin_instance_id: id, provisioning: id === "s3-default" ? S3_SETUP : null },
      };
    }
    const storageRole = /^\/api\/config\/plugin-instances\/([^/]+)\/intake$/.exec(pathname);
    if (method === "GET" && storageRole) {
      // Every sample storage plugin is a destination, not a drop folder.
      const id = decodeURIComponent(storageRole[1] ?? "");
      return { json: { plugin_instance_id: id, revision: 0, intake: null } };
    }
    if (method === "GET" && pathname === `/api/observability/traces/${SAMPLE_TRACE}`) {
      return observabilityTrace();
    }
    const report = /^\/api\/diagnostics\/reports\/([^/]+)$/.exec(pathname);
    if (method === "GET" && report)
      return { json: reportLookup(decodeURIComponent(report[1] ?? "")) };
    const playback = /^\/api\/library\/editions\/([^/]+)\/playback$/.exec(pathname);
    if (method === "GET" && playback) {
      return { json: manifest(decodeURIComponent(playback[1] ?? "")) };
    }
    const patrons = /^\/api\/library\/editions\/([^/]+)\/patrons$/.exec(pathname);
    if (method === "GET" && patrons) {
      return { json: editionPatrons(decodeURIComponent(patrons[1] ?? "")) };
    }
    const heard = /^\/api\/library\/editions\/([^/]+)\/history$/.exec(pathname);
    if (method === "GET" && heard) {
      return { json: heardPlaces(decodeURIComponent(heard[1] ?? "")) };
    }
    const similar = /^\/api\/library\/works\/([^/]+)\/similar$/.exec(pathname);
    if (method === "GET" && similar) {
      const id = decodeURIComponent(similar[1] ?? "");
      return {
        json: {
          state: "ready",
          works: BOOKS.filter((b) => b.id !== id)
            .slice(0, 4)
            .map((b) => workSummary(b)),
        },
      };
    }
    const work = /^\/api\/library\/works\/([^/]+)$/.exec(pathname);
    if (method === "GET" && work && work[1] !== "meaning") {
      const detail = workDetail(decodeURIComponent(work[1] ?? ""));
      return detail ? { json: detail } : { status: 404, json: { error: "no such work" } };
    }
  }
  const routes = viewer === "signed-out" ? SIGNED_OUT : signedIn(viewer);
  return routes[`${method} ${pathname}`]?.(body);
}

/** The Discord webhook notifier, as the notifications catalog lists it. */
const DISCORD_NOTIFIER = {
  plugin_instance_id: "discord-1",
  plugin_key: "platform:bookclerk/discord-webhook",
  name: "Discord webhook",
  channel: true,
  personal: true,
  address_fields: [{ key: "webhook_url", label: "Webhook link", required: true, secret: true }],
  account_mail: false,
  delivery_reports: [],
};

/** The email notifier, as the notifications catalog lists it. */
const EMAIL_NOTIFIER = {
  plugin_instance_id: "email-1",
  plugin_key: "platform:bookclerk/email",
  name: "Email",
  channel: true,
  personal: true,
  address_fields: [{ key: "email", label: "Email address", required: true, secret: false }],
  account_mail: true,
  delivery_reports: [],
};

/**
 * One kind of notification for channels.
 *
 * @param id - Type id.
 * @param title - Its name.
 * @param severity - Its default severity.
 * @returns The catalog's entry.
 */
function channelType(id: string, title: string, severity: string) {
  return { id, audience: "operational", severity, title, source: "", lowest_role: null };
}

/**
 * One kind of notification offered to patrons.
 *
 * @param id - Type id.
 * @param title - Its name.
 * @param lowestRole - The lowest role it may be offered to.
 * @returns The catalog's entry.
 */
function patronType(id: string, title: string, lowestRole: string) {
  return { id, audience: "patron", severity: "info", title, source: "", lowest_role: lowestRole };
}

/**
 * A channel, or a patron's own address, that works.
 *
 * @param id - Destination id.
 * @param kind - `channel` or `personal`.
 * @param instance - The notifier instance that carries it.
 * @param label - Its name.
 * @returns The destination.
 */
function destination(id: string, kind: "channel" | "personal", instance: string, label: string) {
  return {
    id,
    kind,
    plugin_instance_id: instance,
    label,
    failure_count: 0,
    paused_at: null as string | null,
    paused_reason: null as string | null,
    created_at: ago(20 * DAY),
  };
}

/**
 * One row of the delivery log.
 *
 * @param id - Delivery id.
 * @param title - What was sent.
 * @param to - The destination's id.
 * @param state - How it ended.
 * @param reason - Why it failed, or `null`.
 * @returns The row.
 */
function delivery(id: string, title: string, to: string, state: string, reason: string | null) {
  return {
    id,
    notification_id: `${id}-notification`,
    notification_type: "library_new_books",
    title,
    destination_id: to,
    plugin_instance_id: "discord-1",
    state,
    attempts: 1,
    provider_id: null,
    message_id: null,
    place: null,
    report: null,
    recipients: [],
    reason,
    created_at: ago(HOUR),
    updated_at: ago(HOUR),
  };
}

/**
 * Variations of the sample library, for pages that only appear in some
 * states (a fresh install, plugins to configure, a book playing). Each
 * answers some requests differently and leaves the rest to the defaults.
 */
export const SCENARIOS = {
  /** The library uses the Reading Room theme. */
  "theme-reading-room": chosenThemeAnswers("readingRoom"),
  /** The library uses the Harbor theme. */
  "theme-harbor": chosenThemeAnswers("harbor"),
  /** Some books come in more than sound ({@link MORE_FORMATS}). */
  formats: {},
  "two-formats": {},
  "ebooks-only": {},
  /** The signed-in patron keeps their listening to themselves. */
  "stats-hidden": {
    "GET /api/stats/patrons": () => ({
      json: {
        state: "hidden",
        notice: false,
        span: { period: "year", from: "2026-01-01", to: "2026-01-15", time_zone: "UTC" },
        patrons: [],
        board: [],
        now: [],
        latest: [],
        awards: [],
        together: [],
        year: { listened_ms: 0, goal_hours: null, may_set_goal: false, most_played: [] },
        works: [],
      },
    }),
  },
  /** This server is a branch of another library, one of whose plugins waits to be allowed. */
  "branch-of": {
    "GET /api/config/library-consents": () => ({
      json: {
        libraries: [
          {
            library_id: "lib-maple",
            owner_origin: "https://library.maple.example",
            node_id: "node-robin",
            pinned: true,
            state: "active",
            enrolled_at: ago(20 * DAY),
            share_books: true,
            include_branches: false,
            list_members_books: true,
            work_for_members: false,
            keep_member_copies: false,
            keep_copies: true,
            max_jobs: null,
            job_share: 2,
          },
        ],
        consents: [
          {
            library_id: "lib-maple",
            plugin_key: folderKey("echo"),
            requested_version: "0.4.0",
            requested_grant: {
              pluginId: "echo",
              networkMode: "outbound",
              domains: ["api.echo.example", "cdn.echo.example"],
              bindings: ["library"],
              scopes: ECHO_CONSENT.request.scopes,
              memoryMib: 128,
              diskMib: 64,
            },
            requested_scopes: ECHO_CONSENT.scopes,
            requested_artifact: {
              url: "blob:echo-0.4.0.tar.gz",
              archive_sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
              payload_root_sha256:
                "60303ae22b998861bce3b28f33eec1be758a213c86c93c076dbe9f558c11c752",
            },
            request_digest: "5d41402abc4b2a76b9719d911017c592",
            approved_version: null,
            grant: null,
            approved_at: null,
            approved_by: null,
            revoked_at: null,
            updated_at: ago(60),
            state: "awaiting_host_consent",
            pending: [],
          },
        ],
      },
    }),
  },
  /** A fresh install: the operator gets the welcome screen. */
  fresh: {
    "GET /api/config/join": () => ({
      json: {
        fresh: true,
        has_owner: false,
        shared_branch_eligible: true,
        shared_branch_problem: null,
        default_branch_name: "Living room server",
        links: [],
      },
    }),
  },
  /** Things Address and safety asks the operator to look at. */
  attention: {
    "GET /api/config/master-key": () => ({
      json: {
        store: "keychain",
        recovery_copy: "skipped",
        recorded_at: ago(2 * DAY),
        needs_recovery_copy: true,
        recovery_copy_needs: "nothing",
      },
    }),
    "GET /api/diagnostics/reports": () => ({
      json: {
        reports: [
          {
            report_id: "3f2a9c1e-5b7d-4e8a-9c0f-1a2b3c4d5e6f",
            trigger: "error_burst",
            version: "0.4.0",
            sent_at_unix_ms: NOW_MS - 2 * DAY * 60_000,
            access_code: "MAPLE-RIVER-42",
          },
        ],
      },
    }),
  },
  /** This server reads another library's books. */
  window: {
    "GET /api/config/join/window": () => ({
      json: {
        libraries: [
          {
            library_id: "lib-ana",
            owner_origin: "https://ana.example.net",
            node_id: "node-main",
            pinned: true,
            state: "joined",
            enrolled_at: ago(60 * DAY),
            share_books: true,
            include_branches: true,
            work_for_members: false,
            keep_member_copies: false,
            list_members_books: true,
            keep_copies: false,
            running: true,
          },
        ],
        cards: [],
        books: [
          {
            // Also in this library: shown on its own row.
            key: "work:w-pride",
            work_id: "w-pride",
            editions: [
              {
                library_id: "lib-ana",
                owner_origin: "https://ana.example.net",
                store: "libro",
                marketplace: "us",
                product_id: "p-pride",
                formats: ["audio"],
                title: "Pride and Prejudice",
                authors: "Jane Austen",
                narrators: "Iris Vale",
                length_minutes: 707,
                yours: true,
              },
            ],
          },
          {
            key: "ana/emma",
            work_id: null,
            editions: [
              {
                library_id: "lib-ana",
                owner_origin: "https://ana.example.net",
                store: "libro",
                marketplace: "us",
                product_id: "p-emma",
                formats: ["audio"],
                title: "Emma",
                authors: "Jane Austen",
                narrators: "Iris Vale",
                length_minutes: 960,
                yours: true,
              },
            ],
          },
          {
            key: "ana/kim",
            work_id: null,
            editions: [
              {
                library_id: "lib-ana",
                owner_origin: "https://ana.example.net",
                store: "echo",
                marketplace: "us",
                product_id: "p-kim",
                formats: ["audio", "pdf"],
                title: "Kim",
                authors: "Rudyard Kipling",
                narrators: "Theo Marsh",
                length_minutes: 720,
                yours: false,
                request: { work_id: "w-ana-kim", from: "branch" },
              },
            ],
          },
        ],
      },
    }),
  },
  /** The sign-in page offers single sign-on. */
  sso: {
    "GET /api/auth/signin": () => ({
      json: {
        operator_token: true,
        oidc: [
          { id: "google", name: "Google", preset: "google", can_step_up: true },
          { id: "work", name: "Example Co. sign-in", preset: null, can_step_up: true },
        ],
        integrations: [{ id: "echo", name: "Echo Books" }],
        require_second_factor: false,
      },
    }),
  },
  /**
   * The Owner elevated to the operator: an operator session that names them,
   * as the daemon answers it, so the app shows the elevation banner.
   */
  elevated: {
    "GET /api/auth/me": () => ({
      json: {
        authenticated: true,
        role: "operator",
        default_view: "library",
        can_acquire: true,
        acquires_books: true,
        plays_books: true,
        elevated: true,
        administers_nodes: true,
        user: OWNER,
        second_factor: null,
        see_prices: true,
      },
    }),
    "GET /api/auth/sessions": () => ({
      json: {
        sessions: [
          {
            kind: "operator",
            id: 13,
            created_at: ago(1),
            expires_at: ago(-14),
            last_used_at: ago(0),
            is_current: true,
            elevated: true,
            client_label: "Firefox on Linux",
            device_type: "desktop",
            user_agent: null,
          },
          { ...SESSIONS[1]! },
        ],
      },
    }),
  },
  /** A library with no storage: nothing to download a book to or play from. */
  "no-storage": {
    "GET /api/auth/me": () => ({
      json: {
        authenticated: true,
        role: "owner",
        default_view: "library",
        can_acquire: true,
        acquires_books: false,
        plays_books: false,
        elevated: false,
        administers_nodes: true,
        user: OWNER,
        second_factor: { required: false, totp: true, passkey_count: 1, enrolled: true },
        see_prices: true,
      },
    }),
  },
  /** The library requires a second factor the owner has not set up. */
  enroll: {
    "GET /api/auth/me": () => ({
      json: {
        authenticated: true,
        role: "owner",
        default_view: "library",
        can_acquire: true,
        acquires_books: true,
        plays_books: true,
        elevated: false,
        administers_nodes: true,
        user: OWNER,
        second_factor: { required: true, totp: false, passkey_count: 0, enrolled: false },
        see_prices: true,
      },
    }),
    "POST /api/auth/totp/enroll/begin": () => ({
      json: {
        secret: "JBSWY3DPEHPK3PXP",
        otpauth_url: "otpauth://totp/Bookclerk:robin?secret=JBSWY3DPEHPK3PXP&issuer=Bookclerk",
        qr_svg: QR_SVG,
      },
    }),
  },
  /** An install that is only a clerk: its stores are its library's. */
  clerk: {
    "GET /api/portal/sources": () => ({ json: { sources: [] } }),
    "GET /api/portal/connections": () => ({ json: { signing_in: [], connections: [] } }),
    "GET /api/config/clerk": () => ({
      json: {
        cards: [
          {
            library_id: "lib-ana",
            origin: "https://ana.example.net",
            library_name: "Ana's library",
            pinned: false,
            display_name: "Robin",
            clerk_name: "Living room server",
            state: "active",
            signed_in_at: "2026-01-10T12:00:00Z",
          },
        ],
        default_clerk_name: "Living room server",
      },
    }),
    "GET /api/config/clerk/stores": () => ({
      json: {
        may_connect: true,
        stores: [
          { id: "echo", name: "Echo Books", auth: "browser", signing_in: false },
          { id: "libro", name: "Libro.fm", auth: "password", signing_in: false },
        ],
        accounts: [{ store: "echo", account_id: "robin@echo", label: "Robin", active: true }],
      },
    }),
  },
  /**
   * A patron with a linked chat account, and what its plugin changed; also
   * plugins that take link codes.
   */
  "connected-services": {
    "POST /api/me/connected-services/code": () => ({ json: LINK_CODE }),
    "GET /api/plugins/link-codes": () => ({
      json: {
        offers: [
          {
            plugin_key: "s3",
            plugin_name: "Amazon S3",
            name: "a chat server",
            hint: "On the server, type /pair and the code.",
          },
        ],
      },
    }),
    "POST /api/plugins/link-codes": () => ({ json: LINK_CODE }),
    "GET /api/me/connected-services": () => ({
      json: {
        offers: [
          {
            plugin_key: "platform:bookclerk/discord-bot",
            plugin_name: "Discord bot",
            name: "Discord",
            hint: "In Discord, type /link and the code.",
          },
        ],
        accounts: [
          {
            plugin_key: "platform:bookclerk/discord-bot",
            plugin_name: "Discord bot",
            external_id: "80351110224678912",
            label: "@robin on Discord",
            linked_at: ago(12 * DAY),
          },
        ],
        changes: [
          {
            plugin_key: "platform:bookclerk/discord-bot",
            plugin_name: "Discord bot",
            kind: "add_wish",
            title: "The Tide Clock",
            changes: 1,
            changed_at: ago(DAY),
          },
          {
            plugin_key: "platform:bookclerk/discord-bot",
            plugin_name: "Discord bot",
            kind: "set_rating",
            title: "Salt and Lanterns",
            changes: 2,
            changed_at: ago(3 * DAY),
          },
        ],
      },
    }),
  },
  /**
   * A branch patron's linked libraries, and a library's consent page for
   * a patron link (`person:sync`).
   */
  "patron-links": {
    "GET /api/me/linked-libraries": () => ({
      json: {
        libraries: [
          {
            library_id: "lib-ana",
            name: "ana.example.net",
            state: "linked",
            display_name: "Robin",
            linked_at: ago(12 * DAY),
          },
          {
            library_id: "lib-sam",
            name: "books.sam.example.org",
            state: "not_linked",
            display_name: null,
            linked_at: null,
          },
        ],
      },
    }),
    "GET /api/auth/clerk-consent": () => ({
      json: {
        library_name: "Robin's library",
        clerk_name: "living-room.example.net",
        redirect_origin: "https://living-room.example.net",
        user: { id: 1, display_name: "Robin Reader" },
        scope: "person_sync",
      },
    }),
  },
  /** Notifications go to Discord: two channels (one paused), and patrons' own webhooks. */
  notifications: {
    "GET /api/notifications/catalog": () => ({
      json: {
        types: [
          channelType("test", "Test notification", "info"),
          patronType("follow_new_title", "New title from something you follow", "member"),
          channelType("job_failed", "A job failed for good", "warning"),
          channelType("store_sign_in_expired", "A store account needs signing in again", "warning"),
          channelType(
            "library_new_books",
            "New books in the library, for a shared channel",
            "info",
          ),
          patronType("new_books", "New books in the library", "member"),
          patronType("staff_alerts", "Failed jobs and expired store sign-ins", "administrator"),
        ],
        notifiers: [DISCORD_NOTIFIER, EMAIL_NOTIFIER],
      },
    }),
    "GET /api/notifications/channels": () => ({
      json: {
        channels: [
          destination("channel-books", "channel", "discord-1", "Book club"),
          {
            ...destination("channel-staff", "channel", "email-1", "Staff mail"),
            failure_count: 5,
            paused_at: ago(HOUR),
            paused_reason: "the mail server turned the sign-in down",
          },
        ],
      },
    }),
    "GET /api/notifications/routes": () => ({
      json: {
        routes: {
          job_failed: [
            { destination_id: "in-app", min_severity: "warning" },
            { destination_id: "channel-staff", min_severity: "critical" },
          ],
          library_new_books: [{ destination_id: "channel-books", min_severity: "info" }],
        },
      },
    }),
    "GET /api/notifications/offers": () => ({
      json: {
        offers: {
          new_books: [
            { plugin_instance_id: "discord-1", default_on: true, min_role: "member" },
            { plugin_instance_id: "email-1", default_on: false, min_role: "administrator" },
          ],
        },
      },
    }),
    "GET /api/notifications/deliveries": () => ({
      json: {
        deliveries: [
          delivery("send-1", "Treasure Island was added", "channel-books", "delivered", null),
          delivery(
            "send-3",
            "A scan failed",
            "channel-staff",
            "failed",
            "the mail server turned the sign-in down",
          ),
        ],
        next_cursor: null,
      },
    }),
    "GET /api/me/notifications": () => ({
      json: {
        types: [
          {
            id: "new_books",
            title: "New books in the library",
            offers: [
              { plugin_instance_id: "discord-1", name: "Discord webhook", default_on: true },
              { plugin_instance_id: "email-1", name: "Email", default_on: false },
            ],
            on_request: false,
            chosen: true,
            enabled: true,
            destination_ids: ["own-discord"],
          },
          {
            id: "recommended_price_drop",
            title: "Books recommended to you are on sale",
            offers: [
              { plugin_instance_id: "discord-1", name: "Discord webhook", default_on: false },
            ],
            on_request: true,
            chosen: true,
            enabled: true,
            destination_ids: [],
          },
          {
            id: "staff_alerts",
            title: "Failed jobs and expired store sign-ins",
            offers: [{ plugin_instance_id: "email-1", name: "Email", default_on: false }],
            on_request: false,
            chosen: false,
            enabled: true,
            destination_ids: [],
          },
        ],
        destinations: [
          destination("own-discord", "personal", "discord-1", "Discord webhook …5512"),
          {
            ...destination("own-email", "personal", "email-1", "robin@example.com"),
            failure_count: 5,
            paused_at: ago(HOUR),
            paused_reason: "the mail server turned the sign-in down",
          },
        ],
        notifiers: [DISCORD_NOTIFIER, EMAIL_NOTIFIER],
      },
    }),
  },
  /** No plugin that sends notifications is installed. */
  "notifications-none": {
    "GET /api/me/notifications": () => ({
      json: {
        types: [
          {
            id: "recommended_price_drop",
            title: "Books recommended to you are on sale",
            offers: [],
            on_request: true,
            chosen: false,
            enabled: false,
            destination_ids: [],
          },
        ],
        destinations: [],
        notifiers: [],
      },
    }),
  },
} satisfies Record<string, Routes>;

/** A named variation of the sample library. */
export type Scenario = keyof typeof SCENARIOS;
