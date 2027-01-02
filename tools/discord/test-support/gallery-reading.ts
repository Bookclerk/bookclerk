/** Offline snapshots of the reading and listening replies, using invented books and podcasts. */
import type { BookDetails } from "../catalog.ts";
import { readable, REPAINT, type Display } from "../discovery-layout.ts";
import type { Book, RadarAxis, Suits } from "../frames.ts";
import type { Origin } from "../interactions.ts";
import { podcastPage, podcastResults } from "../podcasts.ts";
import { GLOBAL_QUERY_REQUIRED } from "../recommend.ts";
import { booksMessage, catalogMessage, message, EPHEMERAL } from "../render.ts";
import {
  detailMessage,
  librarySeriesResults,
  seriesResults,
  sharedLibraryBooks,
  themeMessage,
  type Recommended,
} from "../render-books.ts";
import { pricingMessage } from "../render-offers.ts";
import { SERIES_PAGE, type MenuComponent } from "../render-parts.ts";
import { publicBook } from "../render-public.ts";
import type { Sample } from "./gallery-sample.ts";

/** One real pre-transport reply with the audience established at command acknowledgement. */
function sample(
  command: "book" | "recommend" | "series" | "podcasts",
  variant: string,
  hidden: boolean,
  reply: Display,
): Sample {
  return { id: command + "-" + variant, command, private: hidden, reply };
}

/** The opening work has both an extended synopsis and a separate edition disclosure. */
const STORY =
  "At dawn the port lights come on for a ship that sank thirty years ago. Its pilot knows the harbor, but every constellation has changed. " +
  "When chartmaker Elin Vale boards the ship, she finds a map of twelve inhabited moons where her instruments show empty space. " +
  "The first moon is due to vanish at the next tide. To find a route back, Elin must persuade her estranged brother to sail with the crew that abandoned him.";

/** Twelve volumes exercise the full middle page with two buttons and the short last page. */
const TITLES = [
  ["The Harbor of Lost Stars", STORY],
  [
    "The Silent Compass",
    "A compass that points toward home traps the crew in a reef of broken satellites.",
  ],
  [
    "A Voyage Under Glass",
    "A city beneath a frozen ocean recruits Elin to chart its first passage to the stars.",
  ],
  [
    "The Wind Collectors",
    "On a moon without an atmosphere, an old pilot makes a living selling the wind.",
  ],
  [
    "The Brass Horizon",
    "A rival fleet has one night to cross the horizon before a solar storm reaches the port.",
  ],
  [
    "The Atlas of Impossible Currents",
    "Every current in the atlas reverses at once, stranding a thousand ships.",
  ],
  ["Bright Water", "A bottle of light washes up on a beach at the edge of the mapped universe."],
  [
    "The Long Night of the Cartographers",
    "A fire in the archives leaves Elin with the only copy of the charts.",
  ],
  [
    "The Orchard in Orbit",
    "A grove of drifting trees hides the entrance to a forgotten customs station.",
  ],
  [
    "The Last Lighthouse",
    "Two keepers disagree about which of the twin suns should rise tomorrow.",
  ],
  ["The Road to Meridian", "The crew must cross a desert floor in the hours between two tides."],
  [
    "A Pilot’s Almanac",
    "A collection of maps and letters from the first voyages beyond the harbor.",
  ],
] as const;

/** Public catalog data, including unpriced links and verified quotes for distinct formats. */
const EDITIONS: BookDetails = {
  description: STORY,
  series: "The Tide Atlas #1",
  genres: ["Space opera", "Mystery", "Adventure"],
  audio: true,
  minutes: 758,
  narrators: ["Robin Chen", "Talia Wren"],
  formats: ["audio", "ebook", "print"],
  cover: "attachment://cover-1.jpg",
  editions: [
    {
      format: "audio",
      isbn: "9780000000019",
      asin: "B000000001",
      imprint: "Tern Audio · 2025 · Unabridged",
    },
    { format: "ebook", isbn: "9780000000026", imprint: "Sandbar Press · 2024 · English" },
    { format: "print", isbn: "9780000000033", imprint: "Sandbar Press · 2024 · 416 pages" },
  ],
  stores: {
    libro: "https://libro.fm/audiobooks/9780000000019",
    appleEbook: "https://books.apple.com/us/book/id23145",
    downpour: "https://downpour.com/products/book-1234",
    thriftBooks: "https://www.thriftbooks.com/w/harbor/1234/item/5678/",
  },
  offers: [
    {
      format: "audio",
      store: "Apple Books",
      price: "$14.99",
      url: "https://books.apple.com/us/audiobook/id12345",
    },
    {
      format: "ebook",
      store: "Apple Books",
      price: "$5.99",
      url: "https://books.apple.com/us/book/id23145",
    },
    {
      format: "print",
      store: "ThriftBooks",
      price: "$12.50",
      url: "https://www.thriftbooks.com/w/harbor/1234/item/5678/",
    },
  ],
};

/** A stable catalog identity and optional metadata for a single result. */
function work(index: number, title: string, authors: string, details?: BookDetails): Recommended {
  return { book: { work: "W" + String(index).padStart(26, "0"), title, authors }, details };
}

/** Each result has a distinct author, with and without series information. */
const SHELF = [
  work(1, TITLES[0][0], "Nia Mercer", EDITIONS),
  ...(
    [
      [
        "Salt on the Solar Wind",
        "Inés Flores",
        "Two lunar smugglers return a stolen ocean one bucket at a time.",
      ],
      [
        "The Ninth Signal",
        "Tariq Noor",
        "A night operator traces a distress call to the retired satellite above her own house.",
      ],
      [
        "A Pocket Full of Planets",
        "Juno Okafor",
        "The empire’s least qualified ambassador accidentally wins a solar system in a card game.",
      ],
      [
        "The Ship at the End of the Pier",
        "Marin Lee",
        "A ferry captain gets one last chance to carry the passengers she left behind.",
      ],
    ] as const
  ).map(([title, authors, description], i) =>
    work(i + 2, title, authors, {
      description,
      audio: i !== 1,
      series: i === 2 ? "The Tin Embassy #2" : "",
      genres: ["Science fiction", "Adventure"],
      formats: i === 1 ? ["ebook", "print"] : ["audio", "print"],
      cover: "attachment://cover-" + String(i + 2) + ".jpg",
    }),
  ),
];

/** A library name for private replies only. */
const LIBRARY = "Portside Audio";

/** The linked shelf uses inert placeholders for short-lived selection handles. */
const LOCAL: Book[] = SHELF.map(({ book, details }, i) => ({
  workId: "L".repeat(44) + String(i),
  title: book.title,
  authors: [book.authors],
  description: details?.description ?? "",
  formats: details?.formats ?? [],
  cover: "https://covers.openlibrary.org/b/id/" + String(i + 1) + "-M.jpg",
  ...(i === 0
    ? { series: "The Tide Atlas", seriesPosition: "1", minutes: 758, narrators: ["Robin Chen"] }
    : {}),
}));

/** The renderer and the delivery code receive the same fixed, normalized radar spokes. */
const RADAR_AXES: readonly RadarAxis[] = [
  { name: "Space opera", share: 1000, bookShare: 900 },
  { name: "Mystery", share: 720, bookShare: 1000 },
  { name: "Political intrigue", share: 490, bookShare: 680 },
  { name: "Adventure", share: 820, bookShare: 760 },
  { name: "Fantasy", share: 600, bookShare: 250 },
  { name: "Friendship", share: 710, bookShare: 520 },
];

/** A matched recording with member pricing, public quotes and a private wishlist action. */
const MEMBER: Suits = {
  held: false,
  percent: 87,
  radar: RADAR_AXES,
  wishlistId: "Q".repeat(48),
  discoverUrl: "https://reader.example.org/books/audio/harbor",
  sample: "https://audio.example.org/sample/harbor",
  offers: [
    {
      audience: "public",
      store: "North Books",
      amount: 1699,
      currency: "USD",
      url: "https://north.example.org/book/1",
    },
    {
      audience: "member",
      store: "Harbor Audio",
      amount: 899,
      currency: "USD",
      credits: 1,
      url: "https://audio.example.org/book/1",
      observedAt: "2027-01-01T11:45:00Z",
    },
  ],
};

/** Ownership suppresses store buttons and opens the linked library instead. */
const OWNED: Suits = {
  held: true,
  percent: 92,
  radar: RADAR_AXES.slice(0, 2),
  libraryUrl: "https://reader.example.org/books/harbor",
};

/** Public and private strongest matches, library selections and price receipts. */
async function bookSamples(): Promise<Sample[]> {
  const first = SHELF[0]!;
  const { book } = first;
  const snapshot = catalogMessage(
    { books: [book], titlesOnly: false },
    new Map([[book.work, EDITIONS]]),
  );
  const member = { library: LIBRARY, suits: MEMBER };
  const owned = { library: LIBRARY, suits: OWNED };
  const separate = { library: LIBRARY };
  const library = (kind: "search" | "detail", ...books: Book[]) =>
    booksMessage(kind, LIBRARY, { books, more: 0 });
  const receipt = (suits: Suits) =>
    pricingMessage(book.title, undefined, { library: LIBRARY, suits });
  return [
    sample("book", "catalog", false, snapshot),
    sample("book", "catalog-text", false, readable(snapshot)),
    sample(
      "book",
      "work-stores",
      false,
      publicBook(
        work(88, "The Vanished Light", "Maya Hsu", {
          audio: true,
          series: "",
          genres: ["Mystery"],
          description:
            "The lighthouse keeper has vanished, leaving only a logbook and a freshly painted door.",
          formats: ["audio", "ebook"],
          editions: [{ format: "audio" }, { format: "ebook", isbn: "9780000000026" }],
          stores: {
            appleAudio: "https://books.apple.com/us/audiobook/id12345",
            appleEbook: "https://books.apple.com/us/book/id23145",
          },
        }),
        true,
      ),
    ),
    sample("book", "catalog-no-embeds", false, readable(publicBook(first, false))),
    sample(
      "book",
      "unidentified",
      false,
      publicBook({ ...first, book: { ...book, work: "" } }, true),
    ),
    sample("book", "titles-only", false, catalogMessage({ books: [book], titlesOnly: true })),
    sample(
      "book",
      "edition-unknown",
      false,
      publicBook(
        work(32, "The Ferry Ledger", "Maya Hsu", {
          audio: false,
          series: "",
          genres: ["History"],
          description: "",
          unspecified: { isbn: "9780000000033", imprint: "Harbor Archives · 1979" },
        }),
        true,
      ),
    ),
    sample(
      "book",
      "library-public",
      false,
      await sharedLibraryBooks("search", { books: LOCAL, more: 0 }, true),
    ),
    sample("book", "library-private", true, library("search", LOCAL[0]!)),
    sample(
      "book",
      "library-owned",
      true,
      library("search", { ...LOCAL[0]!, held: true, libraryUrl: OWNED.libraryUrl!, access: OWNED }),
    ),
    sample("book", "library-unowned", true, library("detail", { ...LOCAL[0]!, access: MEMBER })),
    sample("book", "library-local", true, library("detail", { ...LOCAL[0]!, held: true })),
    sample("book", "library-no-access", true, library("detail", LOCAL[1]!)),
    sample("book", "private-text", true, detailMessage(first, false, member)),
    sample("book", "private-no-uploads", true, readable(detailMessage(first, true, member))),
    sample(
      "book",
      "private-date",
      true,
      detailMessage(
        work(48, "The Quiet Crossing", "Aster Cole", {
          audio: false,
          description: "A letter takes twenty years to reach its destination.",
          genres: [],
          series: "",
          published: "July 1974",
          formats: ["print"],
        }),
      ),
    ),
    sample("book", "private-prices", true, detailMessage(first)),
    sample("book", "private-member", true, detailMessage(first, true, member)),
    sample("book", "private-sparse", true, detailMessage(work(49, "A Port in Winter", ""))),
    sample("book", "pricing-public", true, pricingMessage(book.title, EDITIONS)),
    sample("book", "pricing-member", true, pricingMessage(book.title, EDITIONS, member)),
    sample("book", "pricing-owned", true, pricingMessage(book.title, EDITIONS, owned)),
    sample("book", "pricing-unconfirmed", true, pricingMessage(book.title, EDITIONS, separate)),
    sample(
      "book",
      "pricing-no-link",
      true,
      receipt({ held: false, price: { currency: "JPY", amount: 980 } }),
    ),
    sample(
      "book",
      "pricing-markets",
      true,
      receipt({
        held: false,
        offers: [
          {
            audience: "public",
            store: "Harbor Audio",
            amount: 1499,
            currency: "USD",
            url: "https://audio.example.org/book/1",
          },
          {
            audience: "member",
            store: "Harbor Audio",
            amount: 1499,
            currency: "USD",
            credits: 2,
            url: "https://audio.example.org/book/1",
          },
          {
            audience: "public",
            store: "North Books",
            amount: 999,
            currency: "CAD",
            url: "https://north.example.org/book/1",
          },
        ],
      }),
    ),
    sample(
      "book",
      "pricing-empty",
      true,
      receipt({ held: false, percent: 61, wishlistId: "Z".repeat(48) }),
    ),
    sample(
      "book",
      "pricing-single",
      true,
      receipt({
        held: false,
        price: { currency: "USD", amount: 0, url: "https://audio.example.org/book/1" },
      }),
    ),
    sample("book", "global-empty", false, catalogMessage({ books: [], titlesOnly: false })),
    sample("book", "library-empty", true, library("search")),
    sample("book", "library-missing", true, library("detail")),
    sample(
      "book",
      "shared-empty",
      false,
      await sharedLibraryBooks("search", { books: [], more: 0 }, true),
    ),
    ...(["invalid", "limited", "unavailable"] as const).map((reason) =>
      sample("book", reason, false, catalogMessage(reason)),
    ),
  ];
}

/** Club nominations, private menus, shared library shelves and older peers without handles. */
async function recommendationSamples(): Promise<Sample[]> {
  const theme = "space opera";
  const club = themeMessage(theme, SHELF, { cards: true, buttons: true });
  const list = { books: LOCAL, more: 4 };
  const privateList = (books: readonly Book[], cards = true) =>
    booksMessage("recommend", LIBRARY, { books, more: books.length ? 4 : 0 }, cards);
  const simple = LOCAL.slice(0, 2).map(({ title, authors }) => ({ title, authors }));
  return [
    sample("recommend", "global-empty", true, message(GLOBAL_QUERY_REQUIRED, EPHEMERAL)),
    sample("recommend", "club", false, club),
    sample("recommend", "club-text", false, readable(club)),
    sample(
      "recommend",
      "catalog",
      false,
      themeMessage(theme, SHELF, { cards: true, buttons: false }),
    ),
    sample(
      "recommend",
      "short",
      true,
      themeMessage(
        "Lunar mysteries",
        [
          SHELF[2]!,
          work(8, "The Winter Hush", "Lili Grant", {
            description: "A detective follows a line of boot prints across the moon.",
            series: "",
            genres: ["Mystery"],
            audio: false,
          }),
        ],
        { cards: true, buttons: false },
      ),
    ),
    sample(
      "recommend",
      "single",
      true,
      themeMessage("Nia Mercer", SHELF.slice(0, 1), { cards: true, buttons: false }),
    ),
    sample("recommend", "shared", false, await sharedLibraryBooks("recommend", list, true)),
    sample(
      "recommend",
      "shared-incomplete",
      false,
      await sharedLibraryBooks(
        "recommend",
        { books: [LOCAL[0]!, { title: "The Pilot’s Handbook", authors: [] }], more: 0 },
        false,
      ),
    ),
    sample(
      "recommend",
      "personal-all",
      true,
      booksMessage("recommend", LIBRARY, { books: LOCAL, more: 0 }),
    ),
    sample(
      "recommend",
      "shared-empty",
      false,
      await sharedLibraryBooks("recommend", { books: [], more: 0 }, true),
    ),
    sample("recommend", "personal", true, privateList(LOCAL)),
    sample("recommend", "personal-text", true, privateList(LOCAL, false)),
    sample("recommend", "no-handles", true, privateList([...simple, LOCAL[2]!])),
    sample("recommend", "titles-only", true, privateList(simple)),
    sample("recommend", "personal-empty", true, privateList([])),
  ];
}

/** The same menu persists as a series moves from its public listing to private pages. */
async function seriesSamples(): Promise<Sample[]> {
  const volumes = TITLES.map(([title, description], i) =>
    work(i + 1, title, "Nia Mercer", {
      ...EDITIONS,
      description,
      cover: "attachment://cover-" + String(i + 1) + ".jpg",
    }),
  );
  const menu: MenuComponent = {
    type: 3,
    custom_id: "suits",
    placeholder: "Choose a book for private details",
    min_values: 1,
    max_values: 1,
    options: volumes.map(({ book }, i) => ({
      label: (i === volumes.length - 1 ? "" : "Book " + String(i + 1) + " · ") + book.title,
      description: book.authors,
      value: book.work,
    })),
  };
  const page = (offset: number) =>
    seriesResults(
      offset ? "Books in this series" : "The Tide Atlas",
      menu,
      offset,
      volumes.slice(offset, offset + SERIES_PAGE),
    );
  const first = page(0);
  return [
    sample("series", "first", false, first),
    sample(
      "series",
      "library",
      false,
      await librarySeriesResults("The Tide Atlas", LOCAL.slice(0, 8), true),
    ),
    sample(
      "series",
      "library-private",
      true,
      await librarySeriesResults("The Tide Atlas", LOCAL.slice(0, 8), true, LIBRARY),
    ),
    sample("series", "middle", true, page(SERIES_PAGE)),
    sample("series", "last", true, page(2 * SERIES_PAGE)),
    sample("series", "text", false, readable(first)),
    sample(
      "series",
      "single",
      false,
      seriesResults(
        "The Tide Atlas",
        { ...menu, options: menu.options.slice(0, 1) },
        0,
        volumes.slice(0, 1),
      ),
    ),
  ];
}

/** A local interaction origin used only as a renderer argument. */
const ORIGIN: Origin = {
  application: "1",
  token: "",
  direct: false,
  user: { id: "2", name: "Listener" },
  server: { guild: "3", channel: "4", canPost: true, canPoll: false, installed: true },
};

/** A channel biography long enough to expose the expandable description. */
const SHOW = {
  show: 71,
  title: "The Listening Coast",
  author: "Maris Calder",
  categories: ["Science"],
  language: "eng",
  apple: 50123,
  website: "https://coast.example.org/",
  cover: "https://substackcdn.com/feed/podcast/71/cover.png",
  description:
    "Maris Calder visits the places where land meets water and asks the people who work there what they hear after dark. " +
    "Follow a marine biologist through a winter storm, meet the last keeper of a fog signal and listen to the movement of whales under the ice. " +
    "Each episode pairs an interview with a field recording from a different stretch of coast.",
};

/** Two pages of dated episodes with stable selection keys. */
const EPISODES = [
  "Songs beneath the ice",
  "The lighthouse after dark",
  "A harbor without engines",
  "Recording a storm at sea",
  "How a kelp forest sounds",
  "The first morning ferry",
  "The dam at low tide",
  "Inside a floating laboratory",
  "Migrating with the gray whales",
  "The shallow end of the ocean",
  "A night among the oyster beds",
  "The disappearing island",
].map((title, i) => ({
  id: String(i + 1).padStart(16, "0"),
  title,
  podcast: SHOW.title,
  show: SHOW.show,
  at: Date.UTC(2026, 11, 30) / 1000 - i * 604800,
  seconds: 3910 - i * 116,
  season: 2,
  number: 12 - i,
  explicit: i === 1,
  notes:
    i === 0
      ? "On a frozen inlet, a research crew lowers a microphone through a hole in the ice and waits in silence. " +
        "A few minutes later, the headphones fill with the sound of a whale singing just beneath their feet. " +
        "Maris joins the crew to learn why the song changes every winter and how the scientists recognize the voices of individual whales."
      : "An evening on the water with the scientists, engineers and pilots who know the coast best.",
  ...(i === 0
    ? {
        cover: "https://substackcdn.com/feed/podcast/71/episode.png",
        website: "https://coast.example.org/episodes/12/",
        page: "https://podcasts.apple.com/podcast/id50123?i=50719",
      }
    : {}),
}));

/** Server search, a private show browser, and selections from the catalog and the directory. */
function podcastSamples(): Sample[] {
  const shows = [
    SHOW,
    {
      show: 72,
      title: "The Coastal Almanac",
      author: "Beacon Radio",
      language: "en",
      categories: ["Nature"],
      description: "A weekly guide to tides, wildlife and the changing shore.",
    },
    {
      show: 73,
      title: "Coast to Coast",
      author: "Field Notes",
      language: "en",
      categories: ["Travel"],
      cover: "https://substackcdn.com/feed/podcast/73/cover.png",
    },
    { show: 74, title: "The Harbor Desk" },
  ];
  const search = (kind: "show" | "episode", value: unknown) =>
    podcastResults(ORIGIN, kind, { ok: true, value }, kind === "show" ? "coast" : "ocean sounds");
  const results = search("show", { podcasts: shows, previews: shows.slice(0, 3) });
  const episodes = search("episode", {
    episodes: EPISODES.slice(0, 10),
    previews: EPISODES.slice(0, 3).map((selected) => ({ ...SHOW, selected })),
  });
  const first = EPISODES[0]!;
  const second = EPISODES[1]!;
  const next = EPISODES[9]!.id;
  const latest = { ...SHOW, episodes: EPISODES.slice(0, 10), next };
  const page = (value: unknown, episode?: string, after?: string) =>
    podcastPage(ORIGIN, SHOW.show, episode, after, { ok: true, value });
  const indexed = page({ ...latest, total: EPISODES.length });
  const fallback = EPISODES.slice(0, 3).map(({ title, at, seconds, notes }, i) => ({
    title,
    at,
    seconds,
    notes,
    id: "a-" + String(i + 1),
    page: "https://podcasts.apple.com/podcast/id" + String(SHOW.apple) + "?i=" + String(i + 1),
  }));
  const directory = (id?: string) =>
    podcastPage(ORIGIN, SHOW.show, id, undefined, { ok: true, value: SHOW }, fallback);
  const failure = (reason: string) =>
    podcastPage(ORIGIN, SHOW.show, first.id, undefined, { ok: false, reason });
  const bare = { show: SHOW.show, title: SHOW.title };
  return [
    sample("podcasts", "shows", false, results),
    sample("podcasts", "shows-text", false, readable(results)),
    sample("podcasts", "episodes", false, episodes),
    sample("podcasts", "single", true, search("show", { podcasts: [SHOW], previews: [SHOW] })),
    sample("podcasts", "indexed", true, indexed),
    sample("podcasts", "indexed-text", true, readable(indexed)),
    sample(
      "podcasts",
      "older",
      true,
      page({ ...SHOW, episodes: EPISODES.slice(10), total: EPISODES.length }, undefined, next),
    ),
    sample("podcasts", "recent", true, page(latest)),
    sample("podcasts", "episode", true, page({ ...SHOW, selected: first }, first.id)),
    sample("podcasts", "episode-inherited", true, page({ ...SHOW, selected: second }, second.id)),
    sample(
      "podcasts",
      "episode-sparse",
      true,
      page({ ...bare, selected: { id: first.id, title: first.title } }, first.id),
    ),
    sample("podcasts", "directory", true, directory()),
    sample("podcasts", "directory-episode", true, directory(fallback[0]!.id)),
    sample("podcasts", "directory-expired", true, { ...directory("a-999"), [REPAINT]: true }),
    sample("podcasts", "missing-episodes", true, page(SHOW)),
    sample("podcasts", "missing-artwork", true, page(bare)),
    sample("podcasts", "no-shows", false, search("show", { podcasts: [] })),
    sample("podcasts", "no-episodes", false, search("episode", { episodes: [] })),
    sample("podcasts", "missing", true, { ...failure("missing"), [REPAINT]: true }),
    sample("podcasts", "offline", true, failure("not_loaded")),
    sample("podcasts", "invalid", true, failure("invalid")),
    sample("podcasts", "limited", true, failure("limited")),
  ];
}

/** Build deterministic production messages without fetching covers, prices or feeds. */
export async function readingSamples(): Promise<readonly Sample[]> {
  return [
    ...(await bookSamples()),
    ...(await recommendationSamples()),
    ...(await seriesSamples()),
    ...podcastSamples(),
  ];
}
