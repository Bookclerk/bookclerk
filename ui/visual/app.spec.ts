/**
 * Visual and accessibility check of the web app's full pages.
 *
 * The config serves the app's production build (ui/visual-dist). There is no
 * server behind it: every `/api/` request is answered from the sample
 * library in app/fixtures.ts, each JSON answer checked against the daemon's
 * OpenAPI document first (app/openapi.ts), and the live-updates socket is
 * held open without messages. The clock is fixed, so relative times read the
 * same on every run. A request the samples do not answer, or an answer the
 * document does not allow, fails the test and is named.
 *
 * Each page is checked in light and dark (the app follows
 * `prefers-color-scheme` when its theme is "system") at every viewport
 * project: axe-core, then a full-page screenshot named
 * `app--<page>--<theme>.png`, beside the stories' baselines.
 */
import AxeBuilder from "@axe-core/playwright";
import {
  expect,
  test,
  type Locator,
  type Page,
  type Route,
  type WebSocketRoute,
} from "@playwright/test";
import {
  NOW_MS,
  SAMPLE_TRACE,
  answer,
  folderKey,
  type Scenario,
  type Viewer,
} from "./app/fixtures.ts";
import { saveRecording, startRecording } from "./coverage.ts";
import { documented, mismatches } from "./app/openapi.ts";
import { APP_ORIGIN } from "./servers.ts";

/** Themes every page is rendered in. */
const THEMES = ["light", "dark"] as const;

/** WCAG 2.2 A and AA rule tags axe-core checks, as for the stories. */
const WCAG_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"];

/** One app page to check. */
type AppPage = {
  /** Page name, the screenshot's middle part. */
  name: string;
  /** Who is signed in. */
  viewer: Viewer;
  /** The path opened. */
  path: string;
  /** A variation of the sample library the page needs; default: none. */
  scenario?: Scenario;
  /** Steps after the page loads, such as opening a tab. */
  prepare?: (page: Page) => Promise<void>;
  /**
   * Whether to wait for the network to go quiet after `prepare`; false
   * for a page that holds a request open on purpose. Default: true.
   */
  idle?: boolean;
};

/**
 * Opens a row of a Settings page.
 *
 * @param name - The start of the row's name.
 * @returns A prepare step.
 */
function settingsRow(name: string): (page: Page) => Promise<void> {
  return async (page) => {
    const row = page.locator("details", {
      has: page.locator("summary", { hasText: new RegExp(`^${name}`) }),
    });
    await row.locator("summary").first().click();
    await expect(row.first()).toHaveAttribute("open", "");
  };
}

/**
 * The button of the account menu, which only a signed-in page has.
 *
 * @param page - The browser page.
 * @returns The button.
 */
function accountMenu(page: Page): Locator {
  return page.getByRole("button", { name: /^Account menu/ });
}

/**
 * Opens the account menu.
 *
 * @param page - The browser page.
 */
async function openAccountMenu(page: Page): Promise<void> {
  await accountMenu(page).click();
  await expect(page.getByRole("button", { name: "Sign out" })).toBeVisible();
}

/**
 * Picks a layout for a store search. The sample server keeps no choice, so
 * a page that wants one picks it.
 *
 * @param name - The layout's name.
 * @returns A prepare step.
 */
function storeLayout(name: string): (page: Page) => Promise<void> {
  return async (page) => {
    const choice = page.getByRole("button", { name, exact: true });
    await choice.click();
    await expect(choice).toHaveAttribute("aria-pressed", "true");
    await expect(page.getByRole("button", { name: "Kidnapped", exact: true })).toBeVisible();
  };
}

/** How long the API must go without a request before a page counts as settled. */
const SETTLE_MS = 500;

/** Every page checked. */
const PAGES: AppPage[] = [
  { name: "sign-in", viewer: "signed-out", path: "/" },
  { name: "discover", viewer: "owner", path: "/discover" },
  {
    name: "discover-shelves",
    viewer: "owner",
    path: "/discover",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Shelves", exact: true }).click();
      await expect(page.getByRole("heading", { level: 1, name: "Discover" })).toBeVisible();
    },
  },
  { name: "discover-see-all", viewer: "owner", path: "/discover?shelf=for-you" },
  { name: "library", viewer: "owner", path: "/library" },
  {
    name: "library-covers-filters",
    viewer: "owner",
    path: "/library",
    scenario: "window",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Covers", exact: true }).click();
      await openFilters(page);
      await expect(filterChoice(page, "Mystery")).toBeVisible();
    },
  },
  {
    name: "library-for-you",
    viewer: "owner",
    path: "/library?sort=for_you&match=60",
    prepare: async (page) => {
      await expect(page.getByText("94%")).toBeVisible();
    },
  },
  {
    name: "library-list",
    viewer: "owner",
    path: "/library",
    scenario: "window",
    prepare: async (page) => {
      await page.getByRole("button", { name: "List", exact: true }).click();
    },
  },
  // A library with books in several formats has a tab for each.
  { name: "library-formats", viewer: "owner", path: "/library", scenario: "formats" },
  {
    name: "library-formats-list",
    viewer: "owner",
    path: "/library",
    scenario: "formats",
    prepare: async (page) => {
      await page.getByRole("button", { name: "List", exact: true }).click();
    },
  },
  {
    name: "library-formats-series",
    viewer: "owner",
    path: "/library?browse=series",
    scenario: "formats",
  },
  // A tab that is not listened to: other lists, words and filters.
  {
    name: "library-ebooks",
    viewer: "owner",
    path: "/library?format=ebook",
    scenario: "formats",
  },
  // Two formats leave the title line more room than five.
  { name: "library-two-formats", viewer: "owner", path: "/library", scenario: "two-formats" },
  // A library with nothing to listen to has no tabs, and nothing of a recording.
  { name: "library-ebooks-only", viewer: "owner", path: "/library", scenario: "ebooks-only" },
  {
    name: "library-ebooks-only-list",
    viewer: "owner",
    path: "/library",
    scenario: "ebooks-only",
    prepare: async (page) => {
      await page.getByRole("button", { name: "List", exact: true }).click();
    },
  },
  // A book in three formats, two of them here, with several recordings.
  {
    name: "book-page-formats",
    viewer: "owner",
    path: "/books/w-dracula?from=library",
    scenario: "formats",
  },
  {
    name: "book-page-ebook",
    viewer: "owner",
    path: "/books/w-dracula?from=library&format=ebook",
    scenario: "formats",
  },
  { name: "book-page", viewer: "owner", path: "/books/w-hound?from=library" },
  {
    name: "book-page-tools",
    viewer: "owner",
    path: "/books/w-moby?from=library",
    prepare: async (page) => {
      const main = page.getByRole("main", { name: "Moby-Dick" });
      await main.getByRole("button", { name: "Add to shelf" }).click();
      await main.getByRole("button", { name: /Write a review|Edit/i }).click();
      await main.getByText("What the stores say").click();
      await expect(main.locator("details[open]")).toContainText("Sea Stories");
      await main.getByText("Look after this book").click();
      await expect(main.getByRole("region", { name: "Library tags" })).toBeVisible();
      await main.evaluate((el) => el.parentElement?.scrollTo({ top: 0 }));
    },
  },
  { name: "book-page-store", viewer: "owner", path: "/books/libro/p-sign" },
  { name: "library-series", viewer: "owner", path: "/library?browse=series" },
  { name: "library-narrators", viewer: "owner", path: "/library?browse=narrators" },
  { name: "series-page", viewer: "owner", path: "/series/ser-sherlock-holmes?from=library" },
  { name: "author-page", viewer: "owner", path: "/people/ctb-h-g-wells" },
  {
    name: "author-page-languages",
    viewer: "owner",
    path: "/people/ctb-arthur-conan-doyle",
  },
  {
    name: "author-page-language-open",
    viewer: "owner",
    path: "/people/ctb-arthur-conan-doyle",
    prepare: async (page) => {
      await page.getByRole("heading", { name: "In German" }).click();
      await expect(page.getByText("Das Tal der Angst")).toBeVisible();
    },
  },
  { name: "narrator-page", viewer: "owner", path: "/people/ctb-theo-marsh" },
  {
    name: "person-page-formats",
    viewer: "owner",
    path: "/people/ctb-ada-quill",
    scenario: "formats",
  },
  {
    name: "person-page-one-format",
    viewer: "owner",
    path: "/people/ctb-ada-quill",
    scenario: "formats",
    prepare: async (page) => {
      const tabs = page.getByRole("group", { name: "Format" });
      await tabs.getByRole("button", { name: "Podcasts" }).click();
      await expect(page.getByText("Behind the Microphone")).toBeVisible();
      await expect(page.getByText("Dracula")).toBeHidden();
    },
  },
  { name: "wishlist", viewer: "owner", path: "/wishlist" },
  {
    name: "wishlist-target-price",
    viewer: "owner",
    path: "/wishlist",
    prepare: async (page) => {
      const waiting = page.getByRole("listitem").filter({ hasText: "Waiting for $5.00" });
      await waiting.getByRole("button", { name: /^Tell me at a price/ }).click();
      await expect(page.getByRole("dialog", { name: "Tell me at a price" })).toBeVisible();
    },
  },
  { name: "my-taste", viewer: "owner", path: "/taste" },
  {
    name: "my-taste-stores",
    viewer: "owner",
    path: "/taste",
    prepare: async (page) => {
      const shelf = page.getByRole("region", { name: "Closest to your taste at the stores" });
      await shelf.evaluate((el) => el.scrollIntoView({ block: "end", behavior: "instant" }));
      await expect(shelf.getByText("94%")).toBeVisible();
    },
  },
  { name: "accounts", viewer: "owner", path: "/accounts" },
  // A clerk's Accounts page: the stores of the library it holds a card for.
  {
    name: "accounts-clerk",
    viewer: "owner",
    path: "/accounts",
    scenario: "clerk",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Connect Libro.fm" }).click();
      await expect(page.getByLabel("Libro.fm password")).toBeVisible();
    },
  },
  { name: "status", viewer: "owner", path: "/library-status" },
  { name: "activity", viewer: "owner", path: "/activity" },
  { name: "activity-upkeep", viewer: "operator", path: "/activity?upkeep=1" },
  { name: "observability", viewer: "owner", path: "/observability" },
  {
    name: "observability-data-points",
    viewer: "owner",
    path: "/observability",
    prepare: async (page) => {
      await page.getByLabel("Show", { exact: true }).selectOption({ label: "Custom data points" });
      await page.getByLabel("Dataset", { exact: true }).selectOption("downloads");
      await page.getByLabel("Measure", { exact: true }).selectOption("sum");
      await page.getByLabel("Split by", { exact: true }).selectOption("blob1");
      await page.getByRole("button", { name: "Run", exact: true }).click();
      // The empty blob column is left out of the records.
      await expect(page.getByRole("columnheader", { name: "double1" })).toBeVisible();
      await expect(page.getByRole("columnheader", { name: "blob2" })).toHaveCount(0);
    },
  },
  {
    name: "observability-dashboards",
    viewer: "owner",
    path: "/observability",
    prepare: async (page) => {
      await page.getByRole("tab", { name: "Dashboards" }).click();
      await expect(page.getByRole("img", { name: "Invocations" })).toBeVisible();
    },
  },
  {
    name: "observability-trace",
    viewer: "owner",
    path: `/observability?trace=${SAMPLE_TRACE}`,
    prepare: async (page) => {
      await page.getByRole("button", { name: /plugin call libro\.lookup/ }).click();
    },
  },
  {
    name: "observability-sql",
    viewer: "owner",
    path: "/observability?view=sql&sql=SELECT+*+FROM+logs",
    prepare: async (page) => {
      await expect(page.getByRole("region", { name: "Your query's rows" })).toBeVisible();
    },
  },
  // A phone lists the pages here; a wider screen shows Your account.
  { name: "settings", viewer: "owner", path: "/settings" },
  { name: "settings-account", viewer: "owner", path: "/settings/account" },
  // The Owner with operator access on, beside every page of Settings.
  {
    name: "settings-account-elevated",
    viewer: "owner",
    path: "/settings/account",
    scenario: "elevated",
  },
  { name: "settings-devices", viewer: "owner", path: "/settings/devices" },
  // An outside account linked for a plugin, and what the plugin changed.
  {
    name: "settings-connected-services",
    viewer: "owner",
    path: "/settings/devices",
    scenario: "connected-services",
    prepare: async (page) => {
      await page.getByText("Changed by plugins", { exact: true }).click();
      await page.getByRole("button", { name: "Get a code: Link Discord" }).click();
      await page.getByText("7K3M-9QXT").waitFor();
      const heading = page.getByRole("heading", { name: "Connected services" });
      await heading.evaluate((el) => el.scrollIntoView({ block: "start" }));
    },
  },
  // A patron's own webhook and mail address, the one paused, and the form
  // that adds another.
  {
    name: "settings-your-notifications",
    viewer: "owner",
    path: "/settings/notifications",
    scenario: "notifications",
    prepare: async (page) => {
      for (const row of ["robin@example.com", "Add a place", "New books in the library"]) {
        await settingsRow(row)(page);
      }
    },
  },
  {
    name: "settings-your-notifications-none",
    viewer: "owner",
    path: "/settings/notifications",
    scenario: "notifications-none",
  },
  // The library's channels, what goes to each, and what patrons may have sent.
  {
    name: "settings-library-notifications",
    viewer: "owner",
    path: "/settings/channels",
    scenario: "notifications",
    prepare: async (page) => {
      for (const row of [
        "Staff mail",
        "Add a channel",
        "A job failed",
        "New books in the library(?!,)",
      ]) {
        await settingsRow(row)(page);
      }
    },
  },
  // A branch patron's linked libraries: one linked, one not.
  {
    name: "settings-linked",
    viewer: "owner",
    path: "/settings/linked",
    scenario: "patron-links",
  },
  {
    name: "settings-find",
    viewer: "owner",
    path: "/settings",
    prepare: async (page) => {
      await page
        .getByRole("searchbox", { name: "Find a setting" })
        .filter({ visible: true })
        .fill("factor");
      await expect(
        page.getByRole("link", { name: /^Lost second factor/ }).filter({ visible: true }),
      ).toBeVisible();
    },
  },
  { name: "settings-patrons", viewer: "owner", path: "/settings/patrons" },
  {
    name: "settings-patron-added",
    viewer: "owner",
    path: "/settings/patrons",
    prepare: async (page) => {
      await settingsRow("Add a patron")(page);
      await page.getByLabel("Name", { exact: true }).fill("Ana Reader");
      await page.getByRole("button", { name: "Add", exact: true }).click();
      await expect(page.getByText("Invitation for Ana Reader")).toBeVisible();
    },
  },
  { name: "settings-patron", viewer: "owner", path: "/settings/patrons/3" },
  { name: "settings-look", viewer: "owner", path: "/settings/look" },
  // The example themes: what a chosen look does to pages of each kind.
  {
    name: "settings-look-reading-room",
    viewer: "owner",
    path: "/settings/look",
    scenario: "theme-reading-room",
  },
  {
    name: "library-reading-room",
    viewer: "owner",
    path: "/library",
    scenario: "theme-reading-room",
  },
  { name: "library-harbor", viewer: "owner", path: "/library", scenario: "theme-harbor" },
  {
    name: "sign-in-reading-room",
    viewer: "signed-out",
    path: "/",
    scenario: "theme-reading-room",
  },
  { name: "sign-in-harbor", viewer: "signed-out", path: "/", scenario: "theme-harbor" },
  { name: "settings-rules", viewer: "owner", path: "/settings/rules" },
  { name: "settings-sign-in", viewer: "owner", path: "/settings/signin" },
  {
    name: "settings-sign-in-provider",
    viewer: "operator",
    path: "/settings/signin",
    prepare: settingsRow("Google"),
  },
  { name: "settings-branches", viewer: "owner", path: "/settings/branches" },
  {
    name: "settings-branches-operator",
    viewer: "operator",
    path: "/settings/branches",
    scenario: "branch-of",
    prepare: async (page) => {
      await settingsRow("library.maple.example")(page);
      for (const name of ["Name and owner", "Most it may use", "Books it brings", "About this"]) {
        const row = page.getByRole("region", { name: "Kit's laptop" }).locator("summary");
        await row.filter({ hasText: name }).click();
      }
    },
  },
  { name: "settings-getting", viewer: "operator", path: "/settings/getting" },
  { name: "settings-server", viewer: "operator", path: "/settings/server" },
  { name: "settings-plugins", viewer: "operator", path: "/settings/plugins" },
  { name: "settings-output", viewer: "operator", path: "/settings/files" },
  // Pages and dialogs that open from a page, or appear only in some states.
  {
    name: "settings-plugin-detail",
    viewer: "operator",
    path: "/settings/plugins/s3",
    prepare: async (page) => {
      await settingsRow("Folder per collection")(page);
      await settingsRow("Create what it needs at aws")(page);
    },
  },
  // A plugin that takes the library's code.
  {
    name: "settings-plugin-link-code",
    viewer: "operator",
    path: "/settings/plugins/s3",
    scenario: "connected-services",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Get a code: Connect a chat server" }).click();
      await page.getByText("7K3M-9QXT").scrollIntoViewIfNeeded();
    },
  },
  { name: "settings-plugin-brand", viewer: "operator", path: "/settings/plugins/libro" },
  {
    name: "settings-plugin-notifier",
    viewer: "operator",
    path: "/settings/plugins/email",
    prepare: async (page) => {
      await settingsRow("Sent messages")(page);
      await expect(page.getByText("1 of 2 recipients did not get it")).toBeVisible();
    },
  },
  {
    name: "plugin-consent",
    viewer: "operator",
    path: "/settings/plugins",
    prepare: async (page) => {
      await page.getByRole("switch", { name: "Echo Books on this branch" }).click();
      await expect(page.getByRole("dialog")).toBeVisible();
    },
  },
  {
    // The shield: what a plugin already allowed may do.
    name: "plugin-consent-accepted",
    viewer: "operator",
    path: "/settings/plugins",
    prepare: async (page) => {
      await page.getByRole("button", { name: "What Libro.fm may do" }).click();
      await expect(page.getByRole("dialog")).toBeVisible();
    },
  },
  {
    name: "settings-server-attention",
    viewer: "operator",
    path: "/settings/server",
    scenario: "attention",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Save a recovery copy" }).click();
    },
  },
  {
    name: "settings-reports",
    viewer: "operator",
    path: "/settings/reports",
    scenario: "attention",
    prepare: async (page) => {
      await page.locator("main details summary").first().click();
      await page.getByRole("button", { name: "View", exact: true }).click();
      await expect(page.getByRole("button", { name: "Hide", exact: true })).toBeVisible();
    },
  },
  {
    name: "settings-recovery-codes",
    viewer: "owner",
    path: "/settings/account",
    prepare: async (page) => {
      await settingsRow("Recovery codes")(page);
      await page.getByRole("button", { name: "Make new codes" }).click();
      await expect(page.getByRole("list", { name: "Recovery codes" })).toBeVisible();
    },
  },
  {
    name: "settings-library-card",
    viewer: "owner",
    path: "/settings/linked",
    prepare: settingsRow("Use a card from another library"),
  },
  {
    name: "change-picture",
    viewer: "owner",
    path: "/settings/account",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Change picture" }).click();
      await expect(page.getByRole("dialog")).toBeVisible();
    },
  },
  {
    name: "add-branch",
    viewer: "owner",
    path: "/library",
    prepare: async (page) => {
      await openAccountMenu(page);
      await page.getByRole("button", { name: "Add a branch" }).click();
      await expect(page.getByRole("dialog")).toBeVisible();
    },
  },
  { name: "stats-everyone", viewer: "owner", path: "/stats" },
  { name: "stats-you", viewer: "owner", path: "/stats?tab=you" },
  { name: "stats-library", viewer: "owner", path: "/stats?tab=library" },
  {
    name: "stats-goal",
    viewer: "owner",
    path: "/stats?tab=you",
    prepare: async (page) => {
      const goal = page.getByRole("region", { name: "Goal for the year" });
      await goal.getByRole("button", { name: "Change" }).click();
      await expect(goal.getByRole("spinbutton", { name: "Aim for" })).toBeFocused();
    },
  },
  {
    name: "stats-year",
    viewer: "owner",
    path: "/stats?tab=you",
    prepare: async (page) => {
      await page.getByRole("button", { name: "See your year" }).click();
      await expect(page.getByRole("dialog")).toBeVisible();
    },
  },
  { name: "stats-hidden", viewer: "owner", path: "/stats", scenario: "stats-hidden" },
  { name: "account-menu", viewer: "owner", path: "/wishlist", prepare: openAccountMenu },
  { name: "account-menu-operator", viewer: "operator", path: "/library", prepare: openAccountMenu },
  { name: "library-no-storage", viewer: "owner", path: "/library", scenario: "no-storage" },
  {
    name: "book-page-no-storage",
    viewer: "owner",
    path: "/books/w-hound?from=library",
    scenario: "no-storage",
  },
  { name: "activity-no-storage", viewer: "owner", path: "/activity", scenario: "no-storage" },
  {
    name: "settings-account-no-storage",
    viewer: "owner",
    path: "/settings/account",
    scenario: "no-storage",
  },
  { name: "library-other-libraries", viewer: "owner", path: "/library", scenario: "window" },
  {
    name: "discover-search",
    viewer: "owner",
    path: "/discover",
    prepare: async (page) => {
      const search = page.getByRole("combobox", { name: "Search store catalogs" });
      await search.fill("Stevenson");
      const sent = page.waitForRequest((r) => new URL(r.url()).pathname === "/api/discover/search");
      await search.press("Enter");
      // The sample answers any term, so check the app asked for this one.
      expect(new URL((await sent).url()).searchParams.get("q")).toBe("Stevenson");
      await expect(page.getByRole("button", { name: "Kidnapped", exact: true })).toBeVisible();
    },
  },
  {
    name: "discover-search-list",
    viewer: "owner",
    path: "/discover?q=stevenson",
    prepare: storeLayout("List"),
  },
  {
    name: "discover-search-prices",
    viewer: "owner",
    path: "/discover?q=stevenson",
    prepare: storeLayout("Prices"),
  },
  {
    name: "discover-search-filters",
    viewer: "owner",
    path: "/discover?q=stevenson&owned=hide&genre=Classics",
    prepare: async (page) => {
      await openFilters(page);
      await expect(page.getByRole("checkbox", { name: /^Hide books I have/ })).toBeChecked();
    },
  },
  {
    name: "discover-quick-results",
    viewer: "owner",
    path: "/discover",
    prepare: async (page) => {
      await page.getByRole("combobox", { name: "Search store catalogs" }).fill("Stevenson");
      await expect(
        page.getByRole("dialog", { name: "Quick results" }).getByText("Kidnapped"),
      ).toBeVisible();
    },
  },
  {
    name: "store-book-page",
    viewer: "owner",
    path: "/discover",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Open book" }).click();
      await expect(page).toHaveURL(/\/books\/echo\/p-s0$/);
      await expect(page.getByRole("heading", { name: "Middlemarch", level: 1 })).toBeVisible();
    },
  },
  {
    name: "player",
    viewer: "owner",
    path: "/library",
    idle: false,
    prepare: async (page) => {
      await startPlaying(page);
      // The faces under the bar's line stay in the window, arrows included.
      await expect(page.getByRole("button", { name: /Dana/ }).first()).toBeVisible();
      const wide = await page.evaluate(() => document.documentElement.scrollWidth);
      expect(wide).toBe(page.viewportSize()?.width);
    },
  },
  {
    name: "now-playing",
    viewer: "owner",
    path: "/library",
    idle: false,
    prepare: async (page) => {
      await startPlaying(page);
      await page.getByRole("button", { name: "Open the player" }).first().click();
      await expect(page.getByRole("dialog")).toBeVisible();
    },
  },
  {
    // The player's own address: a reload opens it on the last unfinished book.
    name: "now-playing-patrons",
    viewer: "owner",
    path: "/library",
    idle: false,
    prepare: async (page) => {
      await holdAudio(page);
      await page.goto(`${APP_ORIGIN}/library?player=patrons`);
      // The page under it is read again too; its rows fade in.
      await expect(page.locator("[data-work-id]").first()).toBeVisible();
      const player = page.getByRole("dialog", { name: /^Now playing/ });
      await expect(player.getByText("Ahead of you").first()).toBeVisible();
    },
  },
  { name: "sign-in-sso", viewer: "signed-out", path: "/", scenario: "sso" },
  { name: "second-factor", viewer: "owner", path: "/library", scenario: "enroll" },
  {
    name: "second-factor-app",
    viewer: "owner",
    path: "/library",
    scenario: "enroll",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Set up authenticator" }).click();
      await expect(page.getByRole("img", { name: /QR/i })).toBeVisible();
    },
  },
  { name: "welcome", viewer: "operator", path: "/library", scenario: "fresh" },
  {
    name: "welcome-join",
    viewer: "operator",
    path: "/library",
    scenario: "fresh",
    prepare: async (page) => {
      await page.getByRole("button", { name: /^Join a library/ }).click();
      await expect(page.getByRole("heading", { name: "Join a library" })).toBeVisible();
    },
  },
  {
    name: "welcome-diagnostics",
    viewer: "operator",
    path: "/library",
    scenario: "fresh",
    prepare: async (page) => {
      await page.getByRole("button", { name: /^Start a new library/ }).click();
      await expect(page.getByRole("heading", { name: "Help improve Bookclerk" })).toBeVisible();
    },
  },
  {
    name: "join-approve",
    viewer: "owner",
    path: "/join/approve?client_id=branch&state=s1&code_challenge=c1",
  },
  {
    name: "clerk-approve",
    viewer: "owner",
    path: "/clerk/approve?client_id=clerk&state=s1&code_challenge=c1",
  },
  // A branch asking to link a patron's account (`person:sync`).
  {
    name: "patron-link-approve",
    viewer: "owner",
    path: "/clerk/approve?client_id=bookclerk-clerk&scope=person%3Async&state=s1&code_challenge=c1",
    scenario: "patron-links",
  },
  {
    name: "player-approve",
    viewer: "owner",
    path: "/apps/approve?client_id=player&state=s1&code_challenge=c1",
  },
  // A plugin's one-time address: confirming an outside account.
  { name: "connect-account", viewer: "owner", path: "/connected-services/approve#sample-token" },
  { name: "join-callback", viewer: "operator", path: "/join/callback?code=c1&state=s1" },
  { name: "clerk-callback", viewer: "operator", path: "/clerk/callback?code=c1&state=s1" },
  { name: "link-callback", viewer: "owner", path: "/linked-libraries/callback?code=c1&state=s1" },
  {
    name: "verify-email",
    viewer: "signed-out",
    path: `/verify-email?token=${"0123456789abcdef".repeat(4)}`,
  },
  {
    name: "forgot-password",
    viewer: "signed-out",
    path: "/",
    prepare: async (page) => {
      await page.getByRole("button", { name: "Forgot your password?" }).click();
      await page.getByLabel("Email address").fill("dana@example.com");
      await page.getByRole("button", { name: "Email me a link" }).click();
      await expect(page.getByRole("status")).toContainText("a reset link is on its way");
    },
  },
  {
    name: "reset-password",
    viewer: "signed-out",
    path: `/reset-password?token=${"0123456789abcdef".repeat(4)}`,
  },
  {
    name: "reset-password-recovery-code",
    viewer: "signed-out",
    path: `/reset-password?token=${"0123456789abcdef".repeat(4)}`,
    prepare: async (page) => {
      await page
        .getByRole("button", { name: "Lost your authenticator? Use a recovery code" })
        .click();
      await expect(page.getByLabel("Recovery code")).toBeVisible();
    },
  },
  {
    name: "reset-password-recovery",
    viewer: "signed-out",
    path: `/reset-password?token=${"0123456789abcdef".repeat(4)}`,
    prepare: async (page) => {
      await page
        .getByRole("button", { name: "Lost your authenticator? Use a recovery code" })
        .click();
      await page.getByRole("button", { name: "Lost your recovery codes too?" }).click();
      await expect(page.getByText("Recover without a second factor")).toBeVisible();
    },
  },
  {
    name: "recovery-started",
    viewer: "signed-out",
    path: `/reset-password?token=${"0123456789abcdef".repeat(4)}`,
    prepare: async (page) => {
      await page
        .getByRole("button", { name: "Lost your authenticator? Use a recovery code" })
        .click();
      await page.getByRole("button", { name: "Lost your recovery codes too?" }).click();
      await page.getByLabel("New password", { exact: true }).fill("new horse battery");
      await page.getByLabel("Confirm new password").fill("new horse battery");
      await page.getByRole("button", { name: "Start the recovery" }).click();
      await expect(page.getByRole("heading", { name: "Recovery started" })).toBeVisible();
    },
  },
  {
    name: "cancel-recovery",
    viewer: "signed-out",
    path: `/cancel-recovery?token=${"0123456789abcdef".repeat(4)}`,
  },
  {
    name: "cancel-recovery-done",
    viewer: "signed-out",
    path: `/cancel-recovery?token=${"0123456789abcdef".repeat(4)}`,
    prepare: async (page) => {
      await page.getByRole("button", { name: "Cancel the recovery" }).click();
      await expect(page.getByRole("heading", { name: "Recovery cancelled" })).toBeVisible();
    },
  },
];

/**
 * Leaves the player's audio requests unanswered, so the place stays where
 * it was. The page then never goes idle.
 *
 * @param page - The browser page.
 */
async function holdAudio(page: Page): Promise<void> {
  await page.route(/\/api\/playback\/sessions\/[^/]+\/stream\//, () => {
    // Held.
  });
}

/**
 * Starts the first Continue listening book and pauses it before its audio
 * arrives, so the player shows a fixed place. The audio request is held
 * unanswered, so the page never goes idle (the page sets `idle: false`).
 *
 * @param page - The browser page.
 */
async function startPlaying(page: Page): Promise<void> {
  await holdAudio(page);
  const streaming = page.waitForRequest(/\/stream\//);
  await page
    .getByRole("button", { name: /^Continue / })
    .first()
    .click();
  await streaming;
  // While the book loads, the middle button (labelled Play, showing the
  // throbber) stops it from starting.
  const player = page.getByRole("region", { name: "Player" });
  await player.getByRole("button", { name: "Play", exact: true }).click();
  await expect(player.locator("svg.lucide-play")).toBeVisible();
}

/**
 * Answers the page's API requests from the samples and collects every
 * request they could not answer as documented.
 *
 * @param page - The browser page.
 * @param viewer - Who is signed in.
 * @param scenario - The variation of the sample library, if any.
 * @param live - Handles the live socket, which stays quiet by default.
 * @returns The problems found so far (filled in as requests arrive), and a
 *   wait for the page's API requests to settle.
 */
async function serveSamples(
  page: Page,
  viewer: Viewer,
  scenario?: Scenario,
  live: (socket: WebSocketRoute) => void = () => {},
): Promise<{ problems: string[]; settled: () => Promise<void> }> {
  const problems: string[] = [];
  let pending = 0;
  let last = Date.now();
  await page.routeWebSocket(/\/api\/live$/, live);
  const handle = async (route: Route): Promise<void> => {
    const request = route.request();
    const url = new URL(request.url());
    const label = `${request.method()} ${url.pathname}`;
    let body: unknown = null;
    try {
      body = request.postDataJSON();
    } catch {
      // Not JSON.
    }
    const sample = answer(viewer, request.method(), url.pathname, body, scenario, url.search);
    if (!sample) {
      problems.push(`${label}: no sample answer`);
      await route.fulfill({ status: 404, json: { error: "no sample answer" } });
      return;
    }
    const status = sample.status ?? 200;
    if (sample.body) {
      await route.fulfill({ status, contentType: sample.body.contentType, body: sample.body.text });
      return;
    }
    // The value checked is the value sent: an omitted body is `{}`, an
    // explicit null stays null.
    const json = sample.json === undefined ? {} : sample.json;
    const op = documented(request.method(), url.pathname, status);
    if (!op) problems.push(`${label}: not in the OpenAPI document`);
    else if (op.schema === undefined) problems.push(`${label}: status ${status} is not documented`);
    else if (op.schema) problems.push(...mismatches(json, op.schema).map((m) => `${label}: ${m}`));
    await route.fulfill({ status, json });
  };
  await page.route(/\/api\//, async (route) => {
    pending += 1;
    last = Date.now();
    try {
      await handle(route);
    } finally {
      pending -= 1;
      last = Date.now();
    }
  });
  // A step's own requests (a tab's data) start after the document went
  // idle, so `networkidle` alone would not wait for them.
  const settled = async (): Promise<void> => {
    await expect
      .poll(() => pending === 0 && Date.now() - last >= SETTLE_MS, { intervals: [100] })
      .toBe(true);
  };
  return { problems, settled };
}

/**
 * The colors behind a color-contrast failure, so the message says what to
 * change.
 *
 * @param checks - The node's `any` check results.
 * @returns ` [fg on bg, ratio]`, or nothing for other rules.
 */
function contrast(checks: { id: string; data?: unknown }[]): string {
  const data = checks.find((c) => c.id === "color-contrast")?.data as
    { fgColor?: string; bgColor?: string; contrastRatio?: number } | undefined;
  if (!data?.fgColor) return "";
  return ` [${data.fgColor} on ${data.bgColor ?? "?"}, ${data.contrastRatio ?? "?"}:1]`;
}

/**
 * Opens the Library as a list, one book a row, without the shelves' own
 * requests.
 *
 * @param page - The browser page, its samples already served.
 */
async function openLibraryList(page: Page): Promise<void> {
  const stored = answer("owner", "GET", "/api/preferences")!.json as object;
  await page.route("**/api/preferences", (route) =>
    route.request().method() === "GET"
      ? route.fulfill({ json: { ...stored, library_layout: "list" } })
      : route.fallback(),
  );
  await page.goto(APP_ORIGIN + "/library");
}

/**
 * Opens the Library's filters unless they show already.
 *
 * @param page - The browser page.
 */
async function openFilters(page: Page): Promise<void> {
  const button = page.getByRole("button", { name: /^Filters/ });
  if ((await button.getAttribute("aria-expanded")) === "false") await button.click();
}

/**
 * Leaves the filters: on a phone they cover the page and its books.
 *
 * @param page - The browser page.
 */
async function closeFilters(page: Page): Promise<void> {
  const done = page.getByRole("button", { name: /^Show (\d+ )?books?$/ });
  if (await done.isVisible()) await done.click();
}

/**
 * A value in the open filters.
 *
 * @param page - The browser page.
 * @param name - The value's name; its count follows it.
 * @returns Its checkbox.
 */
function filterChoice(page: Page, name: string): Locator {
  return page.getByRole("checkbox", { name: new RegExp(`^${name}\\b`) });
}

/**
 * Shows only the books at a stage of the patron's own: a phone has the
 * choices among its filters, a wider page beside the search.
 *
 * @param page - The browser page.
 * @param stage - The stage's name.
 */
async function pickStage(page: Page, stage: string): Promise<void> {
  const quick = page
    .getByRole("group", { name: "My progress" })
    .getByRole("button", { name: stage, exact: true });
  await expect(page.getByRole("button", { name: /^Filters/ })).toBeVisible();
  if (await quick.isVisible()) {
    await quick.click();
    return;
  }
  await openFilters(page);
  await page.getByRole("button", { name: "My progress" }).click();
  await filterChoice(page, stage).check();
  await closeFilters(page);
}

/**
 * Puts the Library's books in an order: a phone has it among its filters, a
 * wider page beside the search.
 *
 * @param page - The browser page.
 * @param label - The order's name.
 */
async function pickOrder(page: Page, label: string): Promise<void> {
  const quick = page.getByLabel("Sort by");
  if (await quick.isVisible()) {
    await quick.selectOption({ label });
    return;
  }
  await openFilters(page);
  await page.getByRole("dialog").getByLabel("Sort by").selectOption({ label });
  await closeFilters(page);
}

/**
 * Which library's books the open filters show.
 *
 * @param page - The browser page.
 * @param value - The place, as the page names it (`other`, `host:…`).
 * @returns Its radio button.
 */
function libraryPlace(page: Page, value: string): Locator {
  return page.locator(`input[name="library-place"][value="${value}"]`);
}

test("attachment-only filters show local matches past the linked page boundary", async ({
  page,
}) => {
  await serveSamples(page, "owner", "window");
  const path = "/api/config/join/window";
  const sample = answer("owner", "GET", path, null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const linked = sample.books.find((entry) => !entry.work_id)!;
  const example = answer("owner", "GET", "/api/library/works", null)!.json as {
    works: object[];
  };
  const local = ["Solo", "Zulu"].map((title) => ({
    ...example.works[0]!,
    id: title.toLowerCase(),
    title,
    acquire_status: "acquired",
  }));
  await page.route(/\/api\/library\/works\?/, (route) =>
    route.fulfill({ json: { works: local, next_cursor: null, total: 2 } }),
  );
  const requests: (string | null)[] = [];
  let filtered = false;
  await page.route("**/api/config/join/window?**", (route) => {
    const ids = new URL(route.request().url()).searchParams.get("work_ids");
    if (filtered) requests.push(ids);
    const books =
      ids === null
        ? Array.from({ length: 40 }, (_, n) => ({
            ...linked,
            key: `alpha-${n}`,
            editions: [{ ...linked.editions[0]!, title: `Alpha ${String(n).padStart(2, "0")}` }],
          }))
        : ids.split(",").includes("zulu")
          ? [{ ...linked, key: "work:zulu", work_id: "zulu" }]
          : [];
    return route.fulfill({
      json: { ...sample, books, next_cursor: ids === null ? "more" : undefined },
    });
  });

  await openLibraryList(page);
  await expect(page.getByText("Alpha 00", { exact: true })).toBeVisible();
  filtered = true;
  await openFilters(page);
  await filterChoice(page, "Acquired").check();
  await closeFilters(page);
  const zulu = page.getByText("Zulu", { exact: true });
  await expect(zulu).toBeVisible();
  await expect(page.getByText("Alpha 00", { exact: true })).toHaveCount(0);
  await openFilters(page);
  await libraryPlace(page, "other").check();
  await closeFilters(page);
  await expect(zulu).toBeVisible();
  await expect(page.getByText("Solo", { exact: true })).toHaveCount(0);
  // The server's count is of this library's books, not of the ones shown.
  await expect(page.locator("main p").getByText("1 book", { exact: true })).toBeVisible();
  await expect.poll(() => requests.includes("solo,zulu")).toBe(true);
  expect(requests).toContain("");
  // The unfiltered list may still ask for its next page until the filter is
  // on; from the first filtered request on, every request is filtered.
  expect(requests.slice(requests.findIndex((ids) => ids !== null))).not.toContain(null);
});

test("the full player leads to the page of its book, which puts it up next", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(`${APP_ORIGIN}/library`, { waitUntil: "networkidle" });
  await startPlaying(page);
  await page.getByRole("button", { name: "Open the player" }).first().click();
  const player = page.getByRole("dialog", { name: /^Now playing/ });
  const toBook = async () => {
    await player.getByRole("button", { name: "More", exact: true }).click();
    await page.getByRole("button", { name: "Go to the book" }).click();
    await expect(player).toBeHidden();
    await expect(page).toHaveURL(/\/books\/[^/?]+(\?from=library)?$/);
    await expect(page.locator("h1#book-title")).toHaveText("Dracula");
  };
  await toBook();
  await page.getByRole("button", { name: "Play next" }).click();
  await expect(page.getByText("Dracula is up next.")).toBeVisible();
  // From the page itself the player only closes: Back still leaves the book.
  await page.getByRole("button", { name: "Open the player" }).first().click();
  await toBook();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page).toHaveURL(/\/library$/);
});

test("a list over the small player keeps the keyboard inside", async ({ page, isMobile }) => {
  test.skip(isMobile, "the lists open over the full player on a phone");
  await serveSamples(page, "owner");
  await page.route("**/api/library/editions/*/history", (route) =>
    route.fulfill({ json: { places: [] } }),
  );
  await page.goto(`${APP_ORIGIN}/library`, { waitUntil: "networkidle" });
  await startPlaying(page);
  await page.getByRole("button", { name: "Chapters", exact: true }).click();
  const lists = page.getByRole("dialog", { name: "Player lists" });
  await expect(lists).toBeVisible();
  // A list with nothing to press leaves the chosen tab the only stop.
  await lists.getByRole("tab", { name: "History" }).click();
  await expect(lists.getByText("Places you leave or stop at are listed here.")).toBeVisible();
  const chosen = lists.getByRole("tab", { selected: true });
  await chosen.focus();
  for (const key of ["Tab", "Tab", "Shift+Tab", "Shift+Tab"]) {
    await page.keyboard.press(key);
    await expect(chosen).toBeFocused();
  }
});

test("the full player keeps the keyboard inside where it leaves the volume out", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 768 });
  await serveSamples(page, "owner");
  await page.goto(`${APP_ORIGIN}/library`, { waitUntil: "networkidle" });
  await startPlaying(page);
  await page.getByRole("button", { name: "Open the player" }).first().click();
  const player = page.getByRole("dialog", { name: /^Now playing/ });
  await expect(player).toBeVisible();
  await expect(player.getByRole("slider", { name: "Volume", includeHidden: true })).toBeHidden();
  const close = player.getByRole("button", { name: "Close the player" });
  await close.focus();
  await page.keyboard.press("Shift+Tab");
  // The last control on the screen, not the one that is left out.
  await expect(close).not.toBeFocused();
  await expect(player.locator(":focus")).toBeVisible();
  await page.keyboard.press("Tab");
  await expect(close).toBeFocused();
});

test("recording tabs move on every key press before the pages arrive", async ({ page }) => {
  await serveSamples(page, "owner");
  const path = "/api/series/ser-sherlock-holmes";
  const sample = answer("owner", "GET", path, null)!.json as { track: string };
  let release: () => void = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  const asked: (string | null)[] = [];
  const answered: (string | null)[] = [];
  await page.route(
    (url) => url.pathname === path,
    async (route) => {
      const track = new URL(route.request().url()).searchParams.get("track");
      // The first load answers at once; every track switch waits until all
      // the key presses are in.
      if (asked.push(track) > 1) await held;
      await route.fulfill({ json: { ...sample, track: track ?? sample.track } });
      answered.push(track);
    },
  );

  await page.goto(APP_ORIGIN + "/series/ser-sherlock-holmes?from=library");
  const tab = (i: number) => page.locator(`#series-track-tab-${i}`);
  await expect(tab(1)).toHaveAttribute("aria-selected", "true");
  await tab(1).focus();
  // Three presses from the narration tab: dramatisation, narration,
  // dramatisation. Each waits for its request, still unanswered.
  for (const [n, to] of [0, 1, 0].entries()) {
    await page.keyboard.press("ArrowRight");
    await expect(tab(to)).toBeFocused();
    await expect.poll(() => asked.length).toBe(n + 2);
  }
  expect(answered).toHaveLength(1);
  await expect(tab(1)).toHaveAttribute("aria-selected", "true");
  release();
  await expect.poll(() => answered.length).toBe(4);
  // The last press wins: the dramatisation, which the page did not open on.
  await expect(tab(0)).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tabpanel")).toHaveAttribute("aria-labelledby", "series-track-tab-0");
});

test("a genre keeps a page's books to its own, and the address keeps the genre", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/series/ser-sherlock-holmes?from=library");
  const books = page.getByRole("tabpanel").getByRole("listitem");
  await expect(books).toHaveCount(3);
  const mystery = page.getByRole("group", { name: "Genres" }).getByRole("button", {
    name: "Mystery",
  });
  await mystery.click();
  await expect(mystery).toHaveAttribute("aria-pressed", "true");
  await expect(books).toHaveCount(1);
  await expect(page).toHaveURL(/\?from=library&genre=mystery$/);
  await page.reload();
  await expect(books).toHaveCount(1);
  await expect(page.getByRole("link", { name: "All Mystery in the Library" })).toHaveAttribute(
    "href",
    "/library?genre=mystery",
  );
  // A theme takes the genre's place.
  await page.getByRole("button", { name: "brilliant amateurs" }).click();
  await expect(books).toContainText(["The Sign of the Four"]);
  await page.getByRole("button", { name: "Show all" }).click();
  await expect(books).toHaveCount(3);
  await expect(page).toHaveURL(/\?from=library$/);
});

test("similar authors come from the server again while it still reads books", async ({ page }) => {
  await page.clock.install();
  await serveSamples(page, "owner");
  const path = "/api/contributors/ctb-h-g-wells/similar";
  const sample = answer("owner", "GET", path, null, undefined, "role=author")!.json as {
    similar: object[];
  };
  // One more author with each read, so the list says which answer the page has.
  const authors = [
    ...sample.similar,
    ...["Edith Nesbit", "Bram Stoker"].map((name, i) => ({
      ...sample.similar[1],
      id: `ctb-extra-${i}`,
      name,
    })),
  ];
  let reads = 0;
  await page.route(`**${path}`, (route) => {
    reads += 1;
    return route.fulfill({
      json: { ...sample, pending: true, similar: authors.slice(0, reads) },
    });
  });
  await page.goto(APP_ORIGIN + "/people/ctb-h-g-wells");
  const similar = page.getByRole("region", { name: "Similar authors" });
  await expect(similar.getByRole("listitem")).toHaveCount(1);
  // The page sets its next timer when an answer arrives, so each answer is
  // on the page before the clock moves on. It stops asking after a few
  // reads, though the server is never done.
  for (const n of [2, 3, 4]) {
    await page.clock.fastForward(5_000);
    await expect(similar.getByRole("listitem")).toHaveCount(n);
  }
  await page.clock.fastForward(60_000);
  expect(reads).toBe(4);
  await similar.getByRole("link", { name: /Jules Verne/ }).click();
  await expect(page).toHaveURL(/\/people\/ctb-jules-verne$/);
});

test("a person's page keeps to a format, and their older addresses lead to it", async ({
  page,
}) => {
  await serveSamples(page, "owner", "formats");
  await page.goto(APP_ORIGIN + "/narrators/ctb-ada-quill?from=library");
  await expect(page).toHaveURL(/\/people\/ctb-ada-quill\?from=library$/);
  const main = page.getByRole("main");
  await expect(main.getByText("Narrator and author")).toBeVisible();
  // A book they wrote and read themselves is one of their books only.
  const books = main.getByRole("region", { name: /^Books/ });
  await expect(books.getByRole("listitem")).toHaveCount(1);
  await expect(books).toContainText("The Quiet Between Words");
  await expect(main.getByRole("region", { name: /^Reads/ })).toContainText("Dracula");
  await expect(main.getByRole("region", { name: /^Comics/ })).toContainText("Quill & Lantern");
  await expect(main.getByRole("region", { name: /^Podcasts/ })).toContainText("Microphone");

  const tabs = main.getByRole("group", { name: "Format" });
  await tabs.getByRole("button", { name: "Comics" }).click();
  await expect(page).toHaveURL(/\?from=library&format=comic$/);
  // Among them The Time Machine, which also comes as a comic.
  await expect(main.getByText("Quill & Lantern")).toBeVisible();
  await expect(main.getByText("The Time Machine")).toBeVisible();
  await expect(main.getByText("Behind the Microphone")).toBeHidden();
  await page.reload();
  await expect(tabs.getByRole("button", { name: "Comics" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await tabs.getByRole("button", { name: "All" }).click();
  await expect(page).toHaveURL(/\?from=library$/);
  await expect(main.getByText("Behind the Microphone")).toBeVisible();
});

test("an administrator writes and removes this library's biography", async ({ page }) => {
  await serveSamples(page, "owner");
  const path = "/api/contributors/ctb-theo-marsh";
  const sample = answer("owner", "GET", path)!.json as {
    about: object;
  };
  let written: string | null = null;
  let refuse = true;
  await page.route(`**${path}`, (route) =>
    route.fulfill({
      json: {
        ...sample,
        about: { ...sample.about, ...(written ? { biography: { text: written } } : {}) },
      },
    }),
  );
  await page.route(`**${path}/biography`, async (route) => {
    if (route.request().method() === "DELETE") written = null;
    else if (refuse) {
      refuse = false;
      return route.fulfill({ status: 400, json: { error: "a biography needs some text" } });
    } else written = (route.request().postDataJSON() as { text: string }).text;
    return route.fulfill({ status: 204 });
  });

  await page.goto(APP_ORIGIN + "/people/ctb-theo-marsh");
  const about = page.getByRole("region", { name: "About Theo Marsh" });
  await expect(about).toContainText("No biography of Theo Marsh yet.");
  await about.getByRole("button", { name: "Write one" }).click();
  const box = about.getByRole("textbox", { name: "Biography" });
  await expect(box).toBeFocused();
  await expect(about.getByRole("button", { name: "Save" })).toBeDisabled();
  await box.fill("Reads the long ones. ".repeat(80));
  await about.getByRole("button", { name: "Save" }).click();
  await expect(about.getByRole("alert")).toContainText("a biography needs some text");
  await about.getByRole("button", { name: "Save" }).click();

  await expect(about).toContainText("Written by a librarian here.");
  await about.getByRole("button", { name: "Read more" }).click();
  await expect(about.getByRole("button", { name: "Show less" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await about.getByRole("button", { name: "Edit" }).click();
  await about.getByRole("button", { name: "Remove ours" }).click();
  await expect(about).toContainText("No biography of Theo Marsh yet.");
});

/** Deterministic local rows for exercising the sentinel beyond a full first page. */
function localPageRows(count: number) {
  const sample = answer("owner", "GET", "/api/library/works")!.json as { works: object[] };
  return Array.from({ length: count }, (_, i) => {
    const id = "volume-" + String(i).padStart(3, "0");
    return { ...sample.works[0], id, title: id, acquire_status: "acquired" };
  });
}

test("a linked search skips nonmatches before paging and keeps local relevance order", async ({
  page,
}) => {
  await serveSamples(page, "owner", "window");
  const rows = localPageRows(2);
  await page.route("**/api/library/works?**", (route) => {
    const q = new URL(route.request().url()).searchParams.get("q");
    const works =
      q === "needle"
        ? [
            { ...rows[0], title: "Zulu local needle" },
            { ...rows[1], title: "Alpha local needle" },
          ]
        : [];
    return route.fulfill({ json: { works } });
  });
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const example = sample.books.find((entry) => !entry.work_id)!;
  const inventory = [
    ...Array.from({ length: 20_000 }, (_, i) => "Catalog " + String(i).padStart(5, "0")),
    ...Array.from({ length: 41 }, (_, i) => "Remote needle " + String(i).padStart(2, "0")),
  ];
  const calls: [string, number, number][] = [];
  await page.route("**/api/config/join/window?**", (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (params.has("work_ids")) return route.fulfill({ json: { ...sample, books: [] } });
    const q = params.get("q") ?? "";
    const start = Number(params.get("after"));
    const limit = Number(params.get("limit"));
    calls.push([q, start, limit]);
    const found = inventory.filter((title) => title.toLowerCase().includes(q));
    const books = found.slice(start, start + limit).map((title) => ({
      ...example,
      key: title,
      editions: [{ ...example.editions[0], title }],
    }));
    return route.fulfill({
      json: {
        ...sample,
        books,
        next_cursor: start + limit < found.length ? String(start + limit) : null,
      },
    });
  });
  await openLibraryList(page);
  await expect(page.getByText("Catalog 00000", { exact: true })).toBeVisible();
  calls.length = 0;
  const search = page.getByRole("searchbox", { name: "Search the library" });
  await search.fill("absent");
  await expect(page.getByText("No books match this view.", { exact: false })).toBeVisible();
  expect(calls).toEqual([["absent", 0, 40]]);
  await search.fill("needle");
  await expect(page.getByText("Remote needle 00", { exact: true })).toBeVisible();
  await expect(
    page.getByText(/^(Zulu local needle|Alpha local needle|Remote needle 00)$/),
  ).toHaveText(["Zulu local needle", "Alpha local needle", "Remote needle 00"]);
  await page.getByText("Remote needle 39", { exact: true }).scrollIntoViewIfNeeded();
  await expect(page.getByText("Remote needle 40", { exact: true })).toHaveCount(1);
  expect(calls).toEqual([
    ["absent", 0, 40],
    ["needle", 0, 40],
    ["needle", 40, 40],
  ]);
});

for (const place of ["other", "yours", "host:ana.example.net"]) {
  test(`linked-place search checks matching local titles by work ID in ${place}`, async ({
    page,
  }) => {
    await serveSamples(page, "owner", "window");
    const rows = localPageRows(41).map((row, i) => ({
      ...row,
      title: i === 0 ? "Zulu home needle" : i === 40 ? "Alpha home needle" : "Home needle " + i,
    }));
    let releaseLocal!: () => void;
    const heldLocal = new Promise<void>((resolve) => {
      releaseLocal = resolve;
    });
    await page.route("**/api/library/works?**", async (route) => {
      const params = new URL(route.request().url()).searchParams;
      const q = params.get("q");
      const matches =
        q === "needle" ? rows : q === "solo" ? [{ ...rows[0], title: "Solo home title" }] : [];
      const start = Number(params.get("cursor"));
      const limit = Number(params.get("limit"));
      if (q === "needle" && start === 0) await heldLocal;
      return route.fulfill({
        json: {
          works: matches.slice(start, start + limit),
          next_cursor: start + limit < matches.length ? String(start + limit) : null,
        },
      });
    });
    const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
      libraries: { library_id: string; owner_origin: string }[];
      books: { key: string; work_id: string | null; editions: object[] }[];
    };
    const ana = sample.libraries[0]!;
    const other = { ...ana, owner_origin: "https://other.example.net", library_id: "other" };
    const libraries = [ana, other];
    const example = sample.books.find((entry) => !entry.work_id)!;
    const makeBook = (title: string, id: string | null, library: typeof ana) => ({
      ...example,
      key: id ? "work:" + id : title,
      work_id: id,
      editions: [{ ...example.editions[0], ...library, title, yours: library === ana }],
    });
    const holdings = [
      makeBook("Different linked title", rows[0]!.id, ana),
      makeBook("Other host's edition", rows[20]!.id, other),
      makeBook("Translation", rows[40]!.id, ana),
    ];
    const batches: string[][] = [];
    const catalog: [string | null, string | null][] = [];
    await page.route("**/api/config/join/window?**", (route) => {
      const params = new URL(route.request().url()).searchParams;
      const q = params.get("q");
      const workIds = params.get("work_ids");
      if (workIds !== null) {
        const ids = workIds.split(",").filter(Boolean);
        if (ids.length) batches.push(ids);
        const books = holdings.filter((book) => ids.includes(book.work_id!) && !q);
        return route.fulfill({ json: { ...sample, libraries, books } });
      }
      const after = params.get("after");
      catalog.push([q, after]);
      if (q) {
        expect(params.get("host")).toBe(place.startsWith("host:") ? "ana.example.net" : null);
        expect(params.get("yours") === "true").toBe(place === "yours");
        expect(params.get("limit")).toBe("40");
      }
      const books =
        q === "needle"
          ? Array.from({ length: after ? 1 : 40 }, (_, i) =>
              makeBook("Remote needle " + String(after ? 40 : i).padStart(2, "0"), null, ana),
            )
          : [];
      return route.fulfill({
        json: {
          ...sample,
          libraries,
          books,
          next_cursor: q === "needle" && !after ? "next" : null,
        },
      });
    });
    await openLibraryList(page);
    await openFilters(page);
    await libraryPlace(page, place).check();
    await closeFilters(page);
    await page.waitForLoadState("networkidle");
    catalog.length = 0;
    const search = page.getByRole("searchbox", { name: "Search the library" });
    await search.fill("solo");
    await expect(page.getByText("Solo home title", { exact: true })).toBeVisible();
    expect(catalog).toEqual([["solo", null]]);
    expect(batches).toEqual([[rows[0]!.id]]);
    batches.length = 0;
    // Let the linked response settle first. Changing the search must not
    // look up the previous local page while the new local search is pending.
    const firstLinked = page.waitForResponse((response) => {
      const url = new URL(response.url());
      return url.pathname === "/api/config/join/window" && url.searchParams.get("q") === "needle";
    });
    await search.fill("needle");
    try {
      await (await firstLinked).finished();
      await twoFrames(page);
      expect(batches).toEqual([]);
    } finally {
      releaseLocal();
    }
    const titles = [
      "Zulu home needle",
      ...(place === "other" ? ["Home needle 20"] : []),
      "Alpha home needle",
      "Remote needle 00",
    ];
    await expect(
      page.getByText(/^(Zulu home needle|Home needle 20|Alpha home needle|Remote needle 00)$/),
    ).toHaveText(titles);
    await page.getByText("Remote needle 39", { exact: true }).scrollIntoViewIfNeeded();
    await expect(page.getByText("Remote needle 40", { exact: true })).toHaveCount(1);
    expect(catalog).toEqual([
      ["solo", null],
      ["needle", null],
      ["needle", "next"],
    ]);
    expect(batches).toEqual([rows.slice(0, 40).map((row) => row.id), [rows[40]!.id]]);
  });
}

/**
 * Delivers an intersecting sentinel notification right after the page reads
 * the first local page of a "needle" search, before React has replaced the
 * observer made for the list as it was. The browser can deliver one there
 * too, but only when its frame lands in that gap.
 *
 * @param page - The browser page.
 */
async function hitSentinelBeforeRender(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const live = new Map<Element, () => void>();
    window.IntersectionObserver = class extends IntersectionObserver {
      private readonly report: IntersectionObserverCallback;
      constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
        super(callback, options);
        this.report = callback;
      }
      override observe(target: Element) {
        if (target.hasAttribute("data-load-more")) {
          const hit = [{ target, isIntersecting: true } as unknown as IntersectionObserverEntry];
          live.set(target, () => this.report(hit, this));
        }
        super.observe(target);
      }
      override unobserve(target: Element) {
        live.delete(target);
        super.unobserve(target);
      }
    };
    const original = window.fetch.bind(window);
    window.fetch = async (input, init) => {
      const res = await original(input, init);
      const url = new URL(
        typeof input === "string" ? input : input instanceof URL ? input.href : input.url,
        location.href,
      );
      if (url.pathname !== "/api/library/works" || url.searchParams.get("q") !== "needle") {
        return res;
      }
      if (url.searchParams.has("cursor")) return res;
      const json = res.json.bind(res);
      res.json = async () => {
        const body: unknown = await json();
        // The app's own continuations run first, as microtasks; React's
        // render is a later task than this one.
        const { port1, port2 } = new MessageChannel();
        port1.onmessage = () => {
          for (const report of [...live.values()]) {
            report();
            document.body.dataset.earlyHits = "true";
          }
        };
        port2.postMessage(null);
        return body;
      };
      return res;
    };
  });
}

/**
 * Waits for two animation frames, by when the page has rendered what it has
 * read so far and its observers have reported.
 *
 * @param page - The browser page.
 */
async function twoFrames(page: Page): Promise<void> {
  await page.evaluate(
    () =>
      new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
  );
}

test("a sentinel hit before the render waits for the first linked matches", async ({ page }) => {
  await hitSentinelBeforeRender(page);
  await serveSamples(page, "owner", "window");
  const rows = localPageRows(41);
  const cursors: (string | null)[] = [];
  // The linked search answers first, so the local page is what lands in the gap.
  let releaseLocal!: () => void;
  const heldLocal = new Promise<void>((resolve) => {
    releaseLocal = resolve;
  });
  await page.route("**/api/library/works?**", async (route) => {
    const params = new URL(route.request().url()).searchParams;
    const matches = params.get("q") === "needle" ? rows : [];
    const cursor = params.get("cursor");
    if (matches.length) cursors.push(cursor);
    if (matches.length && !cursor) await heldLocal;
    const start = Number(cursor);
    return route.fulfill({
      json: {
        works: matches.slice(start, start + 40),
        next_cursor: start + 40 < matches.length ? String(start + 40) : null,
      },
    });
  });
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as object;
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const batches: string[][] = [];
  await page.route("**/api/config/join/window?**", async (route) => {
    const ids = new URL(route.request().url()).searchParams.get("work_ids");
    if (ids) {
      batches.push(ids.split(","));
      await held;
    }
    return route.fulfill({ json: { ...sample, books: [], next_cursor: null } });
  });
  await openLibraryList(page);
  await openFilters(page);
  await libraryPlace(page, "other").check();
  await closeFilters(page);
  await page.waitForLoadState("networkidle");
  const linked = page.waitForResponse((response) => {
    const url = new URL(response.url());
    return url.pathname === "/api/config/join/window" && url.searchParams.get("q") === "needle";
  });
  await page.getByRole("searchbox", { name: "Search the library" }).fill("needle");
  await (await linked).finished();
  await twoFrames(page);
  releaseLocal();
  await expect(page.locator("body")).toHaveAttribute("data-early-hits", "true");
  await expect.poll(() => batches.length).toBeGreaterThan(0);
  await twoFrames(page);
  expect(cursors).toEqual([null]);
  release();
  await expect.poll(() => batches.length).toBe(2);
  expect(cursors).toEqual([null, "40"]);
  expect(batches).toEqual([rows.slice(0, 40).map((row) => row.id), [rows[40]!.id]]);
});

test("a background search refresh preserves the loaded range", async ({ page }) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", undefined, (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  const rows = localPageRows(80);
  const limits: number[] = [];
  await page.route(/\/api\/library\/works\?/, (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (!params.get("q")) return route.fallback();
    const start = Number(params.get("cursor")) || 0;
    const limit = Number(params.get("limit"));
    if (start === 0) limits.push(limit);
    return route.fulfill({
      json: {
        works: rows
          .slice(start, start + limit)
          .map((row) =>
            limit === 80 && row.id === "volume-079"
              ? { ...row, title: "volume-079 refreshed" }
              : row,
          ),
        next_cursor: start + limit < rows.length ? String(start + limit) : null,
      },
    });
  });
  await openLibraryList(page);
  await page.getByRole("searchbox", { name: "Search the library" }).fill("volume");
  await page.getByText("volume-039", { exact: true }).scrollIntoViewIfNeeded();
  const last = page.getByText("volume-079", { exact: true });
  await expect(last).toHaveCount(1);
  await page.getByText("volume-000", { exact: true }).scrollIntoViewIfNeeded();
  await expect.poll(() => Boolean(live)).toBe(true);
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["library"] }));
  await expect.poll(() => limits.at(-1)).toBe(80);
  await expect(page.getByText("volume-079 refreshed", { exact: true })).toHaveCount(1);
  await expect(last).toHaveCount(0);
  await expect(page.locator('[data-work-id^="volume-"]')).toHaveCount(80);
});

/**
 * Waits until the held sentinel forwards an intersecting notification after
 * `checkSentinel` is set ([`holdInitialSentinel`]).
 *
 * @param page - The browser page.
 */
async function waitForSentinelHit(page: Page): Promise<void> {
  await expect
    .poll(() => page.evaluate(() => Number(document.body.dataset.sentinelHits ?? 0)))
    .toBeGreaterThan(0);
}

/** Hold the empty list's initial sentinel notification until a test scrolls during a refresh. */
async function holdInitialSentinel(page: Page) {
  await page.addInitScript(() => {
    window.IntersectionObserver = class extends IntersectionObserver {
      constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
        super((entries, observer) => {
          // The rows' covers share the sentinel's observer; they pass through.
          const isSentinel = (entry: IntersectionObserverEntry) =>
            entry.target.hasAttribute("data-load-more");
          const held = !document.body?.dataset.checkSentinel;
          callback(held ? entries.filter((entry) => !isSentinel(entry)) : entries, observer);
          const sentinel = !held && entries.some(isSentinel);
          // Count each intersecting notification the app handled, so a test
          // can tell the busy-loader path actually ran.
          if (sentinel && entries.some((entry) => isSentinel(entry) && entry.isIntersecting)) {
            document.body.dataset.sentinelHits = String(
              Number(document.body.dataset.sentinelHits ?? 0) + 1,
            );
          }
        }, options);
      }
    };
  });
}

for (const delta of [false, true]) {
  test(`pagination resumes after a successful ${delta ? "delta" : "unchanged"} reload`, async ({
    page,
  }) => {
    await holdInitialSentinel(page);
    let live: WebSocketRoute | undefined;
    await serveSamples(page, "owner", undefined, (socket) => {
      socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
      live = socket;
    });
    const rows = localPageRows(41);
    let release!: () => void;
    const paused = new Promise<void>((resolve) => {
      release = resolve;
    });
    let reloading = false;
    let reads = 0;
    await page.route(/\/api\/library\/works\?/, async (route) => {
      const params = new URL(route.request().url()).searchParams;
      if (params.has("cursor")) {
        ++reads;
        return route.fulfill({ json: { works: rows.slice(40), revision: delta ? "r2" : "r1" } });
      }
      if (params.get("since") === "r1") {
        reloading = true;
        await paused;
        return route.fulfill({
          json: {
            works: delta ? [{ ...rows[0], acquire_status: "not_acquired" }] : [],
            changed_ids: delta ? [rows[0]!.id] : [],
            revision: delta ? "r2" : "r1",
          },
        });
      }
      return route.fulfill({
        json: { works: rows.slice(0, 40), next_cursor: "next", revision: "r1" },
      });
    });
    await openLibraryList(page);
    await expect(page.getByText("volume-000", { exact: true })).toBeVisible();
    await expect.poll(() => Boolean(live)).toBe(true);
    live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["library"] }));
    await expect.poll(() => reloading).toBe(true);
    await page.evaluate(() => {
      document.body.dataset.checkSentinel = "true";
    });
    await page.getByText("volume-039", { exact: true }).scrollIntoViewIfNeeded();
    await waitForSentinelHit(page);
    expect(reads).toBe(0);
    release();
    await expect(page.getByText("volume-040", { exact: true })).toHaveCount(1);
    expect(reads).toBe(1);
  });
}

test("a failed revision reset retries page one without restoring its invalidated rows", async ({
  page,
}) => {
  await holdInitialSentinel(page);
  await serveSamples(page, "owner");
  const rows = localPageRows(40);
  const calls: string[] = [];
  let reset = false;
  await page.route(/\/api\/library\/works\?/, (route) => {
    const cursor = new URL(route.request().url()).searchParams.get("cursor");
    calls.push(cursor ?? "first");
    if (cursor) {
      reset = true;
      return route.fulfill({ json: { works: [], revision: "r2" } });
    }
    if (reset && calls.length === 3) return route.fulfill({ status: 503 });
    return route.fulfill({
      json: reset
        ? { works: [{ ...rows[0], id: "recovered", title: "Recovered page" }], revision: "r2" }
        : { works: rows, revision: "r1", next_cursor: "old" },
    });
  });
  await openLibraryList(page);
  const old = page.getByText("volume-039", { exact: true });
  await expect(old).toHaveCount(1);
  await page.evaluate(() => {
    document.body.dataset.checkSentinel = "true";
  });
  await old.scrollIntoViewIfNeeded();
  await waitForSentinelHit(page);
  const retry = page.getByRole("button", { name: "Reload list" });
  await expect(retry).toBeVisible();
  await expect(old).toHaveCount(0);
  expect(calls).toEqual(["first", "old", "first"]);
  await retry.click();
  await expect(page.getByText("Recovered page", { exact: true })).toBeVisible();
  await expect(retry).toHaveCount(0);
  expect(calls).toEqual(["first", "old", "first", "first"]);
});

test("Library covers load within a screen of the viewport and drop ones scrolled past", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  const rows = localPageRows(300).map((row, i) => ({ ...row, cover_path: `/api/covers/row-${i}` }));
  await page.route(/\/api\/library\/works\?/, (route) =>
    route.fulfill({ json: { works: rows, revision: "r1" } }),
  );
  // Covers never answer, so each stays loading until the page drops it.
  const asked = new Set<number>();
  const dropped = new Set<number>();
  const indexOf = (url: string) => Number(/\/api\/covers\/row-(\d+)/.exec(url)?.[1] ?? NaN);
  await page.route(/\/api\/covers\/row-/, (route) => {
    asked.add(indexOf(route.request().url()));
  });
  page.on("requestfailed", (request) => {
    const index = indexOf(request.url());
    if (!Number.isNaN(index)) dropped.add(index);
  });
  await openLibraryList(page);
  const first = page.getByText("volume-000", { exact: true });
  await expect(first).toBeVisible();
  // Which rows want their cover, and which are within 0.9 and 1.1 screens of
  // the list's visible part, read at one moment. Chromium sends at most six
  // requests at once to one HTTP/1.1 origin, so what the page wants is read
  // from its images, not from the requests.
  const covers = () =>
    page.evaluate(() => {
      const area = document.querySelector("[data-page-scroll]")!.getBoundingClientRect();
      const rows = [...document.querySelectorAll("[data-work-id]")];
      const within = (screens: number) =>
        rows.flatMap((row, i) => {
          const box = row.getBoundingClientRect();
          const margin = area.height * screens;
          return box.bottom > area.top - margin && box.top < area.bottom + margin ? [i] : [];
        });
      return {
        wanted: rows.flatMap((row, i) =>
          row.querySelector('img[src*="/api/covers/"]') ? [i] : [],
        ),
        near: within(0.9),
        reach: within(1.1),
      };
    });
  // Rows move while the rest of the page fills in, and the page hears of it a
  // frame later, so this waits until every near row wants its cover and no
  // row out of reach does.
  const coversSettle = () =>
    expect(async () => {
      const { wanted, near, reach } = await covers();
      expect(near.length).toBeGreaterThan(0);
      expect(wanted).toEqual(expect.arrayContaining(near));
      expect(reach).toEqual(expect.arrayContaining(wanted));
    }).toPass({ timeout: 5_000 });
  await coversSettle();
  await expect.poll(() => asked.size).toBeGreaterThan(0);
  const started = [...asked];

  await page.getByText("volume-299", { exact: true }).scrollIntoViewIfNeeded();
  await expect.poll(async () => (await covers()).wanted.includes(299)).toBe(true);
  await coversSettle();
  await expect.poll(() => started.every((index) => dropped.has(index))).toBe(true);
  await expect.poll(() => [...asked].some((index) => index > 250)).toBe(true);
  // Nothing in between was asked for on the way.
  expect([...asked].filter((index) => index > 60 && index < 240)).toEqual([]);
});

test("removed offscreen Library rows leave the visibility observer", async ({ page }) => {
  type Observations = Window & { libraryTargets: () => Element[] };
  await page.addInitScript(() => {
    const targets = new Set<Element>();
    (window as unknown as Observations).libraryTargets = () => [...targets];
    window.IntersectionObserver = class extends IntersectionObserver {
      private rows = new Set<Element>();
      override observe(row: Element) {
        if (row.hasAttribute("data-work-id")) {
          targets.add(row);
          this.rows.add(row);
        }
        super.observe(row);
      }
      override unobserve(row: Element) {
        targets.delete(row);
        this.rows.delete(row);
        super.unobserve(row);
      }
      override disconnect() {
        for (const row of this.rows) targets.delete(row);
        this.rows.clear();
        super.disconnect();
      }
    };
  });
  await serveSamples(page, "owner", "window");
  const rows = localPageRows(40);
  await page.route(/\/api\/library\/works\?/, (route) => {
    const q = new URL(route.request().url()).searchParams.get("q");
    return route.fulfill({
      json: { works: q ? [{ ...rows[0], id: "found", title: "Found row" }] : rows },
    });
  });
  await openLibraryList(page);
  await page.waitForFunction(() =>
    (window as unknown as Observations)
      .libraryTargets()
      .some(
        (row) =>
          row.getAttribute("data-work-id") === "volume-039" &&
          row.getBoundingClientRect().top > innerHeight,
      ),
  );
  await page.getByRole("searchbox", { name: "Search the library" }).fill("Found");
  await expect(page.getByText("Found row", { exact: true })).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as Observations).libraryTargets().filter((row) => !row.isConnected)
            .length,
      ),
    )
    .toBe(0);
});

test("a removed host resets the Library filter and requests all remaining standalone books", async ({
  page,
}) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "operator", "window", (socket) => {
    live = socket;
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: ["libraries"] }));
  });
  const sample = answer("operator", "GET", "/api/config/join/window", null, "window")!.json as {
    libraries: { owner_origin: string; library_id: string }[];
    books: { work_id: string | null; editions: object[] }[];
  };
  const ana = sample.libraries[0]!;
  const other = { ...ana, library_id: "remaining", owner_origin: "https://remaining.example.net" };
  const linked = sample.books.find((book) => !book.work_id)!;
  const entry = (library: typeof ana) => ({
    ...linked,
    key: library.library_id,
    editions: [
      {
        ...linked.editions[0],
        library_id: library.library_id,
        owner_origin: library.owner_origin,
        title: "Book at " + library.library_id,
      },
    ],
  });
  let libraries = [ana, other];
  const requested: (string | null)[] = [];
  await page.route("**/api/config/join/window?**", (route) => {
    const params = new URL(route.request().url()).searchParams;
    const host = params.get("host");
    if (!params.has("work_ids")) requested.push(host);
    const books = params.has("work_ids")
      ? []
      : libraries.filter((lib) => !host || new URL(lib.owner_origin).host === host).map(entry);
    return route.fulfill({ json: { ...sample, libraries, books } });
  });
  await openLibraryList(page);
  await openFilters(page);
  await libraryPlace(page, "host:ana.example.net").check();
  await expect(page.getByText("Book at remaining", { exact: true })).toHaveCount(0);
  await expect.poll(() => Boolean(live)).toBe(true);
  const changeHosts = (next: typeof libraries) => {
    libraries = next;
    requested.length = 0;
    live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  };
  changeHosts([ana]);
  await expect(libraryPlace(page, "host:remaining.example.net")).toHaveCount(0);
  await expect(libraryPlace(page, "host:ana.example.net")).toBeChecked();
  await expect(page.getByText("Book at " + ana.library_id, { exact: true })).toBeVisible();
  expect(requested).toEqual(["ana.example.net"]);
  changeHosts([other]);
  await expect(libraryPlace(page, "all")).toBeChecked();
  await expect(page.getByText("Book at remaining", { exact: true })).toBeVisible();
  expect(requested).toContain(null);
});

test("filtered Library waits for linked matches and retries a failed match without claiming emptiness", async ({
  page,
}) => {
  await serveSamples(page, "owner", "window");
  const rows = localPageRows(1);
  await page.route(/\/api\/library\/works\?/, (route) => route.fulfill({ json: { works: rows } }));
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null }[];
  };
  const linked = sample.books.find((book) => !book.work_id)!;
  let matching = false;
  let paused = false;
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  let fail = true;
  await page.route("**/api/config/join/window?**", async (route) => {
    const ids = new URL(route.request().url()).searchParams.get("work_ids");
    if (matching && ids) {
      paused = true;
      await held;
      if (fail) return route.fulfill({ status: 503 });
      return route.fulfill({
        json: { ...sample, books: [{ ...linked, key: "work:volume-000", work_id: "volume-000" }] },
      });
    }
    return route.fulfill({ json: { ...sample, books: [] } });
  });
  await openLibraryList(page);
  await openFilters(page);
  await filterChoice(page, "Acquired").check();
  await closeFilters(page);
  const book = page.getByText("volume-000", { exact: true });
  await expect(book).toBeVisible();
  matching = true;
  await openFilters(page);
  await libraryPlace(page, "other").check();
  await closeFilters(page);
  await expect.poll(() => paused).toBe(true);
  await expect(page.getByText("Loading the library…", { exact: true })).toBeVisible();
  const empty = page.getByText("No books match this view.", { exact: true });
  await expect(empty).toHaveCount(0);
  release();
  const retry = page.getByRole("button", { name: "Retry linked matches" });
  await expect(retry).toBeVisible();
  await expect(empty).toHaveCount(0);
  fail = false;
  await retry.click();
  await expect(book).toBeVisible();
  await expect(retry).toHaveCount(0);
});

test("linked attachment refreshes preserve local pages and discard a stale scope", async ({
  page,
}) => {
  // Mark when the app has read the body of the stale scope's attachment reply.
  await page.addInitScript(() => {
    const original = window.fetch.bind(window);
    window.fetch = async (input, init) => {
      const res = await original(input, init);
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      if (!url.includes("work_ids=volume-000")) return res;
      const json = res.json.bind(res);
      res.json = async () => {
        const body: unknown = await json();
        queueMicrotask(() => {
          document.body.dataset.staleRead = "true";
        });
        return body;
      };
      return res;
    };
  });
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", "window", (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  const rows = localPageRows(60);
  let localReads = 0;
  await page.route(/\/api\/library\/works\?/, (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (!params.has("since")) return route.fallback();
    ++localReads;
    const start = params.has("cursor") ? 40 : 0;
    return route.fulfill({
      json: {
        works: rows.slice(start, start + 40),
        next_cursor: start === 0 ? "next" : undefined,
        revision: "r1",
      },
    });
  });
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null }[];
    libraries: { node_id: string }[];
  };
  const remote = sample.books.find((entry) => !entry.work_id)!;
  let phase = 0;
  let waiting = false;
  let release!: () => void;
  const paused = new Promise<void>((resolve) => {
    release = resolve;
  });
  let releaseCurrent!: () => void;
  const currentPaused = new Promise<void>((resolve) => {
    releaseCurrent = resolve;
  });
  const refreshed: string[][] = [];
  await page.route("**/api/config/join/window?**", async (route) => {
    const ids = new URL(route.request().url()).searchParams.get("work_ids");
    const links =
      phase === 2
        ? {
            ...sample,
            libraries: sample.libraries.map((link) => ({ ...link, node_id: "rejoined" })),
          }
        : sample;
    if (!ids) return route.fulfill({ json: { ...links, books: [] } });
    const wanted = ids.split(",");
    const scope = phase;
    if (scope === 1) {
      waiting = true;
      await paused;
    }
    if (scope === 2) {
      refreshed.push(wanted);
      await currentPaused;
    }
    const books = wanted
      .filter((id) => scope !== 2 || id === "volume-059")
      .map((id) => ({
        ...remote,
        key: "work:" + id,
        work_id: id,
      }));
    return route.fulfill({ json: { ...links, books } });
  });
  await openLibraryList(page);
  await openFilters(page);
  await filterChoice(page, "Acquired").check();
  await closeFilters(page);
  await openFilters(page);
  await libraryPlace(page, "other").check();
  await closeFilters(page);
  const first = page.getByText("volume-000", { exact: true });
  const last = page.getByText("volume-059", { exact: true });
  await expect(first).toBeVisible();
  await page.getByText("volume-039", { exact: true }).scrollIntoViewIfNeeded();
  await expect(last).toHaveCount(1);
  await first.scrollIntoViewIfNeeded();
  const before = localReads;
  await expect.poll(() => Boolean(live)).toBe(true);
  phase = 1;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await expect.poll(() => waiting).toBe(true);
  // The same links refreshed. Keep the loaded results and scroll position
  // while their replacement attachments are still in flight.
  await expect(first).toBeVisible();
  await expect(last).toHaveCount(1);
  phase = 2;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await expect.poll(() => refreshed.length).toBe(1);
  await expect(first).toHaveCount(0);
  releaseCurrent();
  await expect.poll(() => refreshed.flat().includes("volume-059")).toBe(true);
  await expect(last).toBeVisible();
  // The current scope's reads (which also name volume-000) are done.
  await page.evaluate(() => {
    delete document.body.dataset.staleRead;
  });
  release();
  // The response arriving is not the app handling it: wait until the app
  // has read the stale body, then for a render after it.
  await expect.poll(() => page.evaluate(() => document.body.dataset.staleRead)).toBe("true");
  await page.evaluate(
    () =>
      new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
  );
  await expect(first).toHaveCount(0);
  await expect(last).toBeVisible();
  expect(localReads).toBe(before);
  expect(refreshed.map((ids) => ids.length)).toEqual([40, 20]);
});

test("failed page attachments retry the missing batch and clear denied matches", async ({
  page,
}) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", "window", (socket) => {
    live = socket;
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
  });
  await page.clock.install();
  const rows = localPageRows(60);
  const localReads: string[] = [];
  let unchanged = 0;
  await page.route(/\/api\/library\/works\?/, (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (!params.has("since")) return route.fallback();
    if (params.get("since") === "r1") {
      ++unchanged;
      return route.fulfill({ json: { works: [], changed_ids: [], revision: "r1" } });
    }
    localReads.push(params.toString());
    const second = params.has("cursor");
    return route.fulfill({
      json: {
        works: second ? rows.slice(40) : rows.slice(0, 40),
        revision: "r1",
        next_cursor: second ? null : "next",
      },
    });
  });
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null }[];
  };
  const entry = sample.books.find((book) => !book.work_id)!;
  let phase: "initial" | "offline" | "ok" | "denied" = "initial";
  const requests: number[] = [];
  await page.route("**/api/config/join/window?**", (route) => {
    const ids = new URL(route.request().url()).searchParams.get("work_ids");
    if (!ids) return route.fulfill({ json: { ...sample, books: [] } });
    const wanted = ids.split(",");
    if (phase !== "initial") requests.push(wanted.length);
    if (phase === "offline" && wanted.includes("volume-059")) return route.fulfill({ status: 503 });
    if (phase === "denied") return route.fulfill({ status: 403 });
    const books = wanted.map((id) => ({ ...entry, key: "work:" + id, work_id: id }));
    return route.fulfill({ json: { ...sample, books } });
  });
  await openLibraryList(page);
  await openFilters(page);
  await filterChoice(page, "Acquired").check();
  await closeFilters(page);
  await openFilters(page);
  await libraryPlace(page, "other").check();
  await closeFilters(page);
  const first = page.getByText("volume-000", { exact: true });
  const last = page.getByText("volume-059", { exact: true });
  await expect(first).toBeVisible();
  await page.getByText("volume-039", { exact: true }).scrollIntoViewIfNeeded();
  await expect(last).toHaveCount(1);
  const before = [...localReads];
  phase = "offline";
  await expect.poll(() => Boolean(live)).toBe(true);
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  const retry = page.getByRole("button", { name: "Retry linked matches" });
  await expect(retry).toBeVisible();
  await expect(last).toHaveCount(1);
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["library"] }));
  await expect.poll(() => unchanged).toBeGreaterThan(0);
  await expect(retry).toBeVisible();
  await retry.click();
  await expect.poll(() => requests).toEqual([40, 20, 20]);
  await expect(retry).toBeVisible();
  await page.clock.fastForward(30_000);
  expect(requests).toEqual([40, 20, 20]);
  phase = "ok";
  await page.clock.fastForward(30_001);
  await expect(retry).toHaveCount(0);
  await expect(last).toHaveCount(1);
  expect(requests).toEqual([40, 20, 20, 20]);
  expect(localReads).toEqual(before);
  phase = "denied";
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await expect(last).toHaveCount(0);
  await expect(page.getByText("Couldn't load linked matches.", { exact: false })).toBeVisible();
  await expect(retry).toHaveCount(0);
  await page.clock.fastForward(120_001);
  expect(requests).toEqual([40, 20, 20, 20, 40]);
});

test("a successful linked refresh rechecks a sentinel still in view", async ({ page }) => {
  await holdInitialSentinel(page);
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", "window", (socket) => {
    live = socket;
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
  });
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const example = sample.books.find((entry) => !entry.work_id)!;
  const row = (title: string) => ({
    ...example,
    key: title,
    editions: [{ ...example.editions[0], title }],
  });
  const books = Array.from({ length: 40 }, (_, i) => row("Linked " + String(i).padStart(2, "0")));
  let pause = false;
  let waiting = false;
  let release!: () => void;
  const paused = new Promise<void>((resolve) => {
    release = resolve;
  });
  const appends: string[] = [];
  await page.route("**/api/config/join/window?**", async (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (params.has("work_ids")) return route.fulfill({ json: { ...sample, books: [] } });
    const after = params.get("after");
    if (after) {
      appends.push(after);
      return route.fulfill({ json: { ...sample, books: [row("Linked 40")] } });
    }
    if (pause) {
      waiting = true;
      await paused;
    }
    return route.fulfill({ json: { ...sample, books, next_cursor: pause ? "refreshed" : "old" } });
  });
  await openLibraryList(page);
  await expect(page.getByText("Linked 00", { exact: true })).toBeVisible();
  await expect.poll(() => Boolean(live)).toBe(true);
  pause = true;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await expect.poll(() => waiting).toBe(true);
  await page.evaluate(() => {
    document.body.dataset.checkSentinel = "true";
  });
  await page.getByText("Linked 39", { exact: true }).scrollIntoViewIfNeeded();
  await waitForSentinelHit(page);
  expect(appends).toEqual([]);
  release();
  await expect(page.getByText("Linked 40", { exact: true })).toBeVisible();
  expect(appends).toEqual(["refreshed"]);
});

/**
 * Checks the page with axe-core against the WCAG rules.
 *
 * @param page - The browser page.
 */
async function expectNoViolations(page: Page): Promise<void> {
  const axe = await new AxeBuilder({ page }).withTags(WCAG_TAGS).analyze();
  expect(
    axe.violations.map(
      (v) =>
        `${v.id}: ${v.help} (${v.nodes.map((n) => `${n.target.join(" ")}${contrast(n.any)}`).join(", ")})`,
    ),
  ).toEqual([]);
}

/** Tallest page a full-page screenshot may show, in CSS pixels: Chromium's limit. */
const MAX_PAGE_HEIGHT = 16_384;

/** Most times the viewport is grown before the page counts as unrolled. */
const MAX_GROWS = 6;

/** Data attribute that names a scrolling area between measurements. */
const AREA_ATTR = "data-visual-area";

/** One scrolling area: how tall it shows and how much it hides, in CSS pixels. */
type Area = {
  /** Its client height. */
  shown: number;
  /** How far its content runs past what it shows. */
  hidden: number;
};

/**
 * Measures every area of the page that scrolls vertically and hides
 * something, the document included (key "document").
 *
 * @param page - The browser page.
 * @returns Each area by a key that stays the same between measurements.
 */
async function scrollAreas(page: Page): Promise<Record<string, Area>> {
  return page.evaluate((attr) => {
    const areas: Record<string, Area> = {};
    const root = document.scrollingElement ?? document.documentElement;
    areas.document = { shown: root.clientHeight, hidden: root.scrollHeight - root.clientHeight };
    let next = document.querySelectorAll(`[${attr}]`).length;
    for (const el of document.querySelectorAll<HTMLElement>("*")) {
      const { overflowY } = getComputedStyle(el);
      if (overflowY !== "auto" && overflowY !== "scroll") continue;
      const hidden = el.scrollHeight - el.clientHeight;
      if (hidden <= 0 && !el.hasAttribute(attr)) continue;
      if (!el.hasAttribute(attr)) el.setAttribute(attr, String(next++));
      areas[el.getAttribute(attr) ?? ""] = { shown: el.clientHeight, hidden };
    }
    return areas;
  }, AREA_ATTR);
}

/**
 * The most any of `keys` hides, or any area when `keys` is undefined.
 *
 * @param areas - From `scrollAreas`.
 * @param keys - The areas that count.
 * @returns The hidden height; 0 when they show everything.
 */
function mostHidden(areas: Record<string, Area>, keys?: Set<string>): number {
  let most = 0;
  for (const [key, area] of Object.entries(areas)) {
    if (!keys || keys.has(key)) most = Math.max(most, Math.ceil(area.hidden));
  }
  return most;
}

/**
 * Grows the viewport until the page's own scrolling shows all of its
 * content, as a screen tall enough for the whole page would.
 *
 * The app scrolls inside its layout rather than the document, so a plain
 * full-page screenshot is only the screen. A taller viewport lays the page
 * out at its full length instead (lazy images load, long lists render), and
 * an element pinned to the bottom of the screen ends up below everything.
 * Only areas that grow with the screen count, whatever their height: a list
 * with a fixed height inside the page keeps scrolling, so when nothing else
 * hides anything the viewport goes back and there is no full page.
 *
 * @param page - The browser page.
 * @param steady - Waits for the page to settle after a resize.
 * @returns Whether the page was unrolled (and so has a full page).
 */
async function unroll(page: Page, steady: () => Promise<void>): Promise<boolean> {
  const viewport = page.viewportSize();
  if (!viewport) return false;
  const before = await scrollAreas(page);
  let hidden = mostHidden(before);
  if (hidden === 0) return false;
  let height = Math.min(MAX_PAGE_HEIGHT, viewport.height + hidden);
  await page.setViewportSize({ width: viewport.width, height });
  await steady();
  let areas = await scrollAreas(page);
  // The areas the taller screen made taller (or showed more of).
  const growing = new Set(
    Object.entries(before)
      .filter(([key, area]) => {
        const now = areas[key];
        return area.hidden > 0 && now !== undefined && (now.shown > area.shown || now.hidden <= 0);
      })
      .map(([key]) => key),
  );
  if (growing.size === 0) {
    await page.setViewportSize(viewport);
    await steady();
    return false;
  }
  hidden = mostHidden(areas, growing);
  for (let grows = 1; grows < MAX_GROWS && hidden > 0 && height < MAX_PAGE_HEIGHT; grows += 1) {
    height = Math.min(MAX_PAGE_HEIGHT, height + hidden);
    await page.setViewportSize({ width: viewport.width, height });
    await steady();
    areas = await scrollAreas(page);
    const left = mostHidden(areas, growing);
    if (left >= hidden) break;
    hidden = left;
  }
  return true;
}
/**
 * Opens a page with the samples behind it, runs its steps and waits until it
 * looks settled.
 *
 * @param page - The browser page.
 * @param p - The page to open.
 * @param theme - The colour scheme to show it in.
 * @returns The API problems seen so far, and the wait to repeat after a
 *   change to the page.
 */
async function openSettled(
  page: Page,
  p: AppPage,
  theme: (typeof THEMES)[number],
): Promise<{ problems: string[]; steady: () => Promise<void> }> {
  const { problems, settled } = await serveSamples(page, p.viewer, p.scenario);
  await page.clock.setFixedTime(NOW_MS);
  await page.emulateMedia({ colorScheme: theme });
  await page.goto(APP_ORIGIN + p.path, { waitUntil: "networkidle" });
  try {
    await p.prepare?.(page);
  } catch (err) {
    // A step that found nothing often means a request went unanswered.
    throw new Error(`${String(err)}\nAPI problems so far: ${problems.join("; ") || "none"}`);
  }
  const steady = async (): Promise<void> => {
    if (p.idle !== false) {
      await page.waitForLoadState("networkidle");
      await settled();
    }
    await page.evaluate(async () => {
      await document.fonts.ready;
      // Finish entrance animations (a dialog fading in) so axe and the
      // screenshot see the settled page; endless ones (spinners) stay.
      for (const animation of document.getAnimations()) {
        if (animation.effect?.getComputedTiming().endTime !== Infinity) animation.finish();
      }
      await Promise.all(
        [...document.images].map((img) =>
          // A lazy cover past the edge of a sideways shelf, or far under the
          // screen or in a closed section, never loads.
          img.complete ||
          !img.checkVisibility() ||
          img.getBoundingClientRect().left >= innerWidth ||
          img.getBoundingClientRect().top >= innerHeight
            ? null
            : img.decode().catch(() => null),
        ),
      );
    });
  };
  await steady();
  await expectNoPluginKeys(page);
  expect(problems, "API requests the samples answer as the OpenAPI document says").toEqual([]);
  return { problems, steady };
}

for (const p of PAGES) {
  for (const theme of THEMES) {
    test(`app ${p.name} (${theme})`, async ({ page }, testInfo) => {
      await startRecording(page);
      const { problems, steady } = await openSettled(page, p, theme);
      await expectNoViolations(page);

      if (testInfo.project.name !== "phone") {
        await expect(page).toHaveScreenshot(`app--${p.name}--${theme}.png`, { fullPage: true });
      } else {
        // What the phone's screen shows, then, when the page scrolls, the
        // whole page as if scrolled through, in its own screenshot that the
        // review comment links from this one's row.
        // Soft, so a changed screen still lets the full page be compared:
        // the baselines bot proposes only screenshots the comparison saw
        // differ, and a stopped test would hide the full page's change.
        await expect.soft(page).toHaveScreenshot(`app--${p.name}--${theme}.png`);
        if (await unroll(page, steady)) {
          // Recheck the grown page: content scrolled into view must pass too.
          await expectNoViolations(page);
          await expect.soft(page).toHaveScreenshot(`app--${p.name}--full--${theme}.png`, {
            fullPage: true,
          });
        }
      }
      expect(problems, "API requests the samples answer as the OpenAPI document says").toEqual([]);
      await saveRecording(page, testInfo);
    });
  }
}

/**
 * Checks that the page shows no plugin key: the samples load plugins from a
 * folder, whose key is the path to it.
 *
 * @param page - The open page.
 */
async function expectNoPluginKeys(page: Page): Promise<void> {
  const shown = await page.evaluate(() => {
    const said = [...document.querySelectorAll("[title], [aria-label], [placeholder], [alt]")]
      .flatMap((el) =>
        ["title", "aria-label", "placeholder", "alt"].map((name) => el.getAttribute(name)),
      )
      .filter((text) => text !== null);
    return [...document.body.innerText.split("\n"), ...said].filter((text) =>
      /\b(?:path|platform|cargo|npm|pypi|registry):(?:file|https?|bookclerk)[:/]/.test(text),
    );
  });
  expect(shown, "plugins go by their names, never by their keys").toEqual([]);
}

/**
 * Pages also shot very wide and on a phone held sideways, in light only, to
 * keep the check quick: the main pages, and one of each kind of layout.
 */
const SIZED_PAGES = new Set([
  "sign-in",
  "discover",
  "discover-search",
  "library",
  "library-formats",
  "library-list",
  "book-page",
  "series-page",
  "wishlist",
  "stats-everyone",
  "stats-you",
  "stats-library",
  "my-taste",
  "accounts",
  "status",
  "activity",
  "observability",
  "settings-account",
  "settings-plugins",
  "plugin-consent",
  "player",
  "now-playing",
]);

/**
 * The extra sizes. Their screenshots carry the size in their name and sit in
 * the desktop folder, since they are not projects of their own.
 */
const EXTRA_SIZES = [
  { name: "wide", use: { viewport: { width: 3440, height: 1440 } } },
  {
    name: "sideways",
    use: { viewport: { width: 844, height: 390 }, isMobile: true, hasTouch: true },
  },
];

for (const size of EXTRA_SIZES) {
  test.describe(`${size.name} window`, () => {
    test.use(size.use);
    for (const p of PAGES.filter(({ name }) => SIZED_PAGES.has(name))) {
      test(`app ${p.name} (${size.name})`, async ({ page }, testInfo) => {
        test.skip(testInfo.project.name !== "desktop", "sets its own size; runs once");
        const { problems } = await openSettled(page, p, "light");
        await expectNoViolations(page);
        await expect(page).toHaveScreenshot(`app--${p.name}--${size.name}--light.png`);
        expect(problems, "API requests the samples answer as the OpenAPI document says").toEqual(
          [],
        );
      });
    }
  });
}

test("every page shot at the extra sizes exists", () => {
  const names = new Set(PAGES.map(({ name }) => name));
  expect([...SIZED_PAGES].filter((name) => !names.has(name))).toEqual([]);
});

test("a book opened from Stats goes back to the same stats", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/stats?period=month");
  const latest = page.getByRole("region", { name: "Latest listens" });
  await expect(latest.getByRole("listitem").first()).toContainText("started");
  await expect(latest).toContainText("reviewed");
  await latest
    .getByRole("button", { name: /Treasure Island/ })
    .first()
    .click();
  await expect(page).toHaveURL(/\/books\/w-treasure\?from=stats$/);
  await expect(page.getByRole("heading", { level: 1, name: "Treasure Island" })).toBeVisible();
  await expect(page.getByRole("link", { name: "Stats" }).first()).toHaveAttribute(
    "aria-current",
    "page",
  );
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page).toHaveURL(/\/stats\?period=month$/);
  await expect(page.getByRole("button", { name: "Month" })).toHaveAttribute("aria-pressed", "true");
  expect(problems).toEqual([]);
});

test("Stats keeps the tab, the days and the order in its address", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  const asked: string[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.pathname.startsWith("/api/stats/")) asked.push(url.pathname + url.search);
  });
  await page.goto(APP_ORIGIN + "/stats");
  const board = page.getByRole("region", { name: "Leaderboard" });
  await expect(board.getByRole("listitem").first()).toContainText("Sam Shelver");
  await board.getByRole("combobox", { name: "Rank by" }).selectOption("New authors");
  await expect(page).toHaveURL(/\/stats\?rank=authors$/);
  await expect(board.getByRole("listitem").first()).toContainText("You");
  await page.getByRole("button", { name: "Month" }).click();
  await expect(page).toHaveURL(/period=month/);
  await expect.poll(() => asked.at(-1)).toContain("/api/stats/patrons?period=month");

  // The arrow keys move between the tabs, and Back returns to the last one.
  await page.getByRole("tab", { name: "Everyone" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "You" })).toBeFocused();
  await expect(page.getByRole("region", { name: "Your calendar" })).toBeVisible();
  await expect(page).toHaveURL(/tab=you/);
  await page.goBack();
  await expect(board).toBeVisible();
  await page.reload();
  await expect(board.getByRole("combobox", { name: "Rank by" })).toHaveValue("authors");
  expect(problems).toEqual([]);
});

test("a patron hides from Stats and joins in again", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  const sent: [string, unknown][] = [];
  let shares = true;
  const shown = answer("owner", "GET", "/api/stats/patrons")!.json as object;
  const hidden = answer("owner", "GET", "/api/stats/patrons", null, "stats-hidden")!.json as object;
  await page.route("**/api/stats/patrons?**", (route) =>
    route.fulfill({ json: shares ? shown : hidden }),
  );
  await page.route("**/api/sharing/me", (route) => {
    const body = route.request().postDataJSON() as { stats: boolean };
    sent.push(["sharing", body]);
    shares = body.stats;
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/stats/settings", (route) => {
    sent.push(["settings", route.request().postDataJSON()]);
    return route.fallback();
  });
  await page.goto(APP_ORIGIN + "/stats");
  await page.getByRole("button", { name: "Hide me" }).click();
  await expect(page.getByRole("region", { name: "You are hidden" })).toBeVisible();
  await expect(page.getByText("Sam Shelver")).toHaveCount(0);
  await page.getByRole("button", { name: "Join in" }).click();
  await expect(page.getByRole("region", { name: "Leaderboard" })).toBeVisible();
  expect(sent.filter(([what]) => what === "sharing")).toEqual([
    ["sharing", { stats: false }],
    ["sharing", { stats: true }],
  ]);
  expect(sent).toContainEqual(["settings", { notice_seen: true }]);
  expect(problems).toEqual([]);
});

test("Stats shows whose taste is close and what they finished, and does without", async ({
  page,
}) => {
  const { problems } = await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/stats");
  const closest = page.getByRole("region", { name: "Closest to your taste" });
  await expect(closest.getByRole("listitem")).toHaveCount(2);
  await expect(closest.getByRole("listitem").first()).toContainText("You both like Gothic");
  await expect(closest.getByRole("listitem").first()).toContainText("84% alike");
  const fitting = page.getByRole("region", { name: "Others finished these, and they fit you" });
  await expect(fitting.getByRole("listitem").nth(1)).toContainText("Kit Patron and Sam Shelver");
  await expect(fitting.getByRole("listitem").first()).toContainText("match with your taste");
  expect(problems).toEqual([]);

  // The rest of the page does not need them.
  await page.route("**/api/stats/taste", (route) =>
    route.fulfill({ status: 500, json: { error: "the library could not be read" } }),
  );
  await page.reload();
  await expect(page.getByRole("region", { name: "Leaderboard" })).toBeVisible();
  await expect(closest).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a patron sets a goal, and sees every book of their year", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  const goals: unknown[] = [];
  page.on("request", (request) => {
    if (request.method() !== "PATCH" || !request.url().endsWith("/api/stats/settings")) return;
    const body = request.postDataJSON() as object;
    if ("goal" in body) goals.push(body.goal);
  });
  // The page reads again after a save, and gets what was saved.
  await page.route(/\/api\/stats\/me(\?|$)/, async (route) => {
    const goal = goals.at(-1);
    if (!goal) return route.fallback();
    const url = new URL(route.request().url());
    const sample = answer("owner", "GET", url.pathname, null, undefined, url.search)!;
    return route.fulfill({
      json: { ...(sample.json as object), goal: { ...(goal as object), done: 21 } },
    });
  });
  await page.goto(APP_ORIGIN + "/stats?tab=you");
  const card = page.getByRole("region", { name: "Goal for the year" });
  await card.getByRole("button", { name: "Change" }).click();
  const target = card.getByRole("spinbutton", { name: "Aim for" });
  await expect(target).toBeFocused();
  await target.fill("0");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(card.getByRole("alert")).toHaveText("Enter a whole number from 1 to 8,784.");
  await target.fill("300");
  await card.getByRole("combobox", { name: "Of" }).selectOption("Hours");
  await card.getByRole("button", { name: "Save" }).click();
  await expect(target).toHaveCount(0);
  expect(goals).toEqual([{ kind: "hours", target: 300 }]);
  await expect(card).toContainText("21 of 300 hours");

  const open = page.getByRole("button", { name: "See your year" });
  await open.click();
  const year = page.getByRole("dialog", { name: "Your 2026 in books" });
  await expect(year.getByRole("listitem")).toHaveCount(2);
  await expectNoViolations(page);
  await page.keyboard.press("Escape");
  await expect(year).toHaveCount(0);
  await expect(open).toBeFocused();
  expect(problems).toEqual([]);
});

test("a patron is shown as hidden though the note could not be put away", async ({ page }) => {
  await serveSamples(page, "owner");
  let shares = true;
  const hidden = answer("owner", "GET", "/api/stats/patrons", null, "stats-hidden")!.json as object;
  await page.route("**/api/stats/patrons?**", (route) =>
    shares ? route.fallback() : route.fulfill({ json: hidden }),
  );
  await page.route("**/api/sharing/me", (route) => {
    shares = (route.request().postDataJSON() as { stats: boolean }).stats;
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/stats/settings", (route) =>
    route.fulfill({ status: 500, json: { error: "the choice could not be saved" } }),
  );
  await page.goto(APP_ORIGIN + "/stats");
  await page.getByRole("button", { name: "Hide me" }).click();
  await expect(page.getByRole("region", { name: "You are hidden" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Join in" })).toBeEnabled();
  await expect(page.getByRole("alert")).toHaveText("the choice could not be saved");
});

test("a goal saved while the period changes leaves the new period on the page", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  const asked: (string | null)[] = [];
  await page.route(/\/api\/stats\/me\?/, (route) => {
    const url = new URL(route.request().url());
    const period = url.searchParams.get("period");
    asked.push(period);
    const sample = answer("owner", "GET", url.pathname, null, undefined, url.search)!.json as {
      span: object;
    };
    return route.fulfill({ json: { ...sample, span: { ...sample.span, period } } });
  });
  let save = () => {};
  const held = new Promise<void>((resolve) => (save = resolve));
  await page.route("**/api/stats/settings", async (route) => {
    await held;
    return route.fallback();
  });
  await page.goto(APP_ORIGIN + "/stats?tab=you");
  const card = page.getByRole("region", { name: "Goal for the year" });
  await card.getByRole("button", { name: "Change" }).click();
  await card.getByRole("button", { name: "Save" }).click();
  await page.getByRole("button", { name: "Month" }).click();
  await expect.poll(() => asked).toEqual(["year", "month"]);
  save();
  await expect(card.getByRole("spinbutton", { name: "Aim for" })).toHaveCount(0);
  expect(asked).toEqual(["year", "month", "month"]);
  await expect(page.locator("[aria-busy=true]")).toHaveCount(0);
});

test("a period that cannot be read never shows another period's totals", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.route("**/api/stats/me?*period=week*", (route) =>
    route.fulfill({ status: 500, json: { error: "the library could not be read" } }),
  );
  await page.goto(APP_ORIGIN + "/stats?tab=you");
  const calendar = page.getByRole("region", { name: "Your calendar" });
  await expect(calendar).toBeVisible();
  await page.getByRole("button", { name: "Week" }).click();
  await expect(page.getByRole("alert")).toHaveText("the library could not be read");
  await expect(calendar).toHaveCount(0);
  await page.getByRole("button", { name: "Year" }).click();
  await expect(calendar).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("a session that ended leaves Stats for the sign-in page", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.route("**/api/stats/me?*period=week*", (route) =>
    route.fulfill({ status: 401, json: { error: "sign in again" } }),
  );
  await page.goto(APP_ORIGIN + "/stats?tab=you");
  await expect(page.getByRole("region", { name: "Your calendar" })).toBeVisible();
  await page.getByRole("button", { name: "Week" }).click();
  await expect(page.getByRole("region", { name: "Your calendar" })).toHaveCount(0);
  await expect(page.getByRole("tab")).toHaveCount(0);
});

test("the operator sees only the library's stats", async ({ page }) => {
  const { problems } = await serveSamples(page, "operator");
  await page.goto(APP_ORIGIN + "/stats");
  await expect(page.getByRole("region", { name: "Added each month" })).toBeVisible();
  await expect(page.getByRole("tab")).toHaveCount(0);
  expect(problems).toEqual([]);
});

test("the Library's shelves step aside for a filter, a search and See all, and come back", async ({
  page,
}) => {
  const { problems } = await serveSamples(page, "owner");
  const queries: URLSearchParams[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.pathname === "/api/library/works") queries.push(url.searchParams);
  });
  await page.goto(APP_ORIGIN + "/library");
  const waiting = page.getByRole("region", { name: "Waiting to be acquired" });
  const added = page.getByRole("region", { name: "Recently added" });
  const listed = page.locator("[data-work-id]");
  await expect(added).toBeVisible();
  // Nothing in the samples waits, so that shelf is left out.
  await expect(waiting).toHaveCount(0);
  await expect(listed).toHaveCount(10);

  await pickStage(page, "Finished");
  await expect(listed).toHaveCount(1);
  await expect(added).toHaveCount(0);
  expect(JSON.parse(queries.at(-1)?.get("filters") ?? "null")).toEqual({ progress: ["finished"] });
  await expect(page.getByText("1 book", { exact: true })).toBeVisible();
  const back = page.getByRole("button", { name: "Back to shelves" });
  await back.click();
  await expect(added).toBeVisible();
  await expect(listed).toHaveCount(10);

  await openFilters(page);
  await filterChoice(page, "Mystery").check();
  await filterChoice(page, "Fantasy").check();
  await expect(listed).toHaveCount(3);
  await filterChoice(page, "Queued").check();
  await expect(listed).toHaveCount(1);
  expect(JSON.parse(queries.at(-1)?.get("filters") ?? "null")).toEqual({
    genre: ["mystery", "fantasy"],
    status: ["queued"],
  });
  await page.getByRole("button", { name: "Clear all" }).click();
  await closeFilters(page);
  await expect(added).toBeVisible();

  await page.getByRole("button", { name: "See all of Recently added" }).click();
  await expect(page.getByLabel("Sort by")).toHaveValue("added");
  await expect(added).toHaveCount(0);
  await expect(listed.first()).toHaveAttribute("data-work-id", "w-sherlock");
  await back.click();
  await page.getByRole("searchbox", { name: "Search the library" }).fill("wells");
  await expect(listed).toHaveCount(2);
  await expect(added).toHaveCount(0);
  expect(problems).toEqual([]);
});

test("the Library orders and filters by taste, and the match can be hidden", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  const stored = answer("owner", "GET", "/api/preferences")!.json as object;
  let shown = true;
  let refuse = false;
  await page.route("**/api/preferences", (route) => {
    if (route.request().method() === "PATCH") {
      if (refuse) return route.fulfill({ status: 503 });
      shown = (route.request().postDataJSON() as { show_taste_match: boolean }).show_taste_match;
    }
    return route.fulfill({ json: { ...stored, show_taste_match: shown } });
  });
  const listed = page.locator("[data-work-id]");
  const matches = page.getByText(/% match with your taste$/);
  await page.goto(APP_ORIGIN + "/library");
  await expect(matches.first()).toBeAttached();
  // Marks past the edge of a sideways shelf stay inside it: they never make
  // the page itself scroll sideways.
  const pastTheEdge = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(pastTheEdge, "pixels the page scrolls sideways").toBeLessThanOrEqual(0);
  await page.getByRole("button", { name: "Covers", exact: true }).click();
  await expect(listed).toHaveCount(10);
  // Nothing beside the book being heard, or one whose match is not known.
  await expect(listed.filter({ hasText: "Dracula" }).getByText("91%")).toHaveCount(0);
  await expect(matches).toHaveCount(7);

  await pickOrder(page, "For you");
  await expect(listed.first()).toHaveAttribute("data-work-id", "w-frankenstein");
  await expect(page).toHaveURL(/[?&]sort=for_you(&|$)/);
  await openFilters(page);
  await filterChoice(page, "80% or better").check();
  await expect(listed).toHaveCount(4);
  await closeFilters(page);
  await expect(page).toHaveURL(/[?&]match=80(&|$)/);
  await page.reload();
  await expect(listed).toHaveCount(4);
  await expect(page.getByLabel("Sort by")).toHaveValue("for_you");
  await expect(matches).toHaveCount(3);

  const openPreferences = async () => {
    await accountMenu(page).click();
    await page.getByRole("button", { name: "Preferences" }).click();
  };
  const choice = page.getByRole("checkbox", { name: "Show how well books match my taste" });
  await openPreferences();
  refuse = true;
  await choice.click();
  await expect(page.getByRole("dialog").getByRole("alert")).toBeVisible();
  await expect(choice).toBeChecked();
  refuse = false;
  await choice.uncheck();
  await expect(matches).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.reload();
  await expect(listed).toHaveCount(4);
  await expect(matches).toHaveCount(0);
  expect(problems).toEqual([]);
});

test("the Library keeps the layout a person picks, or says when it cannot", async ({ page }) => {
  await serveSamples(page, "owner");
  const stored = answer("owner", "GET", "/api/preferences")!.json as object;
  let layout = "covers";
  let refuse = false;
  await page.route("**/api/preferences", (route) => {
    if (route.request().method() === "PATCH") {
      if (refuse) return route.fulfill({ status: 503 });
      layout = (route.request().postDataJSON() as { library_layout: string }).library_layout;
    }
    return route.fulfill({ json: { ...stored, library_layout: layout } });
  });
  await page.goto(APP_ORIGIN + "/library");
  const choice = (name: string) => page.getByRole("button", { name, exact: true });
  await expect(choice("Covers")).toHaveAttribute("aria-pressed", "true");
  await choice("List").click();
  await expect.poll(() => layout).toBe("list");
  await page.reload();
  await expect(choice("List")).toHaveAttribute("aria-pressed", "true");
  refuse = true;
  await choice("Covers").click();
  await expect(page.getByRole("alert")).toContainText("for this visit only");
  await expect(choice("Covers")).toHaveAttribute("aria-pressed", "true");
});

test("a layout chosen on a second visit outlasts a save the first left waiting", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  const stored = answer("owner", "GET", "/api/preferences")!.json as object;
  const saved: string[] = [];
  let saving = 0;
  let overlapped = false;
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/api/preferences", async (route) => {
    if (route.request().method() === "PATCH") {
      const { library_layout } = route.request().postDataJSON() as { library_layout: string };
      overlapped ||= saving > 0;
      saving += 1;
      if (saved.length === 0) await held;
      saved.push(library_layout);
      saving -= 1;
    }
    const library_layout = saved.at(-1) ?? "shelves";
    return route.fulfill({ json: { ...stored, library_layout } });
  });
  await page.goto(APP_ORIGIN + "/library");
  const choice = (name: string) => page.getByRole("button", { name, exact: true });
  await choice("Covers").click();
  await expect.poll(() => saving).toBe(1);
  await choice("List").click();
  await page.getByRole("link", { name: "Wishlist" }).first().click();
  await expect(page).toHaveURL(/\/wishlist$/);
  await page.goBack();
  await choice("Shelves").click();
  release();
  await expect.poll(() => saved).toEqual(["covers", "shelves"]);
  expect(overlapped).toBe(false);
  await page.reload();
  await expect(choice("Shelves")).toHaveAttribute("aria-pressed", "true");
});

test("ending an impersonation reads the layout of the person who is back", async ({ page }) => {
  await serveSamples(page, "owner");
  const me = answer("owner", "GET", "/api/auth/me")!.json as object;
  const stored = answer("owner", "GET", "/api/preferences")!.json as object;
  let over = false;
  await page.route("**/api/auth/me", (route) =>
    route.fulfill({
      json: over
        ? me
        : { ...me, impersonating: { user_id: 2, display_name: "Ben", expires_in_secs: 900 } },
    }),
  );
  await page.route("**/api/auth/impersonate", (route) => {
    over = true;
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/preferences", (route) =>
    route.fulfill({ json: { ...stored, library_layout: over ? "list" : "covers" } }),
  );
  await page.goto(APP_ORIGIN + "/library");
  const choice = (name: string) => page.getByRole("button", { name, exact: true });
  await expect(choice("Covers")).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(choice("List")).toHaveAttribute("aria-pressed", "true");
});

test("each person's own choice decides whether books show their taste match", async ({ page }) => {
  await serveSamples(page, "owner");
  const me = answer("owner", "GET", "/api/auth/me")!.json as object;
  const stored = answer("owner", "GET", "/api/preferences")!.json as object;
  let over = false;
  await page.route("**/api/auth/me", (route) =>
    route.fulfill({
      json: over
        ? me
        : { ...me, impersonating: { user_id: 2, display_name: "Ben", expires_in_secs: 900 } },
    }),
  );
  await page.route("**/api/auth/impersonate", (route) => {
    over = true;
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/preferences", (route) =>
    route.fulfill({ json: { ...stored, show_taste_match: over } }),
  );
  await page.goto(APP_ORIGIN + "/library");
  const matches = page.getByText(/% match with your taste$/);
  await expect(page.locator("[data-work-id]").first()).toBeVisible();
  // The dialog holds what it read: that must not outlast the person either.
  await accountMenu(page).click();
  await page.getByRole("button", { name: "Preferences" }).click();
  await expect(
    page.getByRole("checkbox", { name: "Show how well books match my taste" }),
  ).not.toBeChecked();
  await page.keyboard.press("Escape");
  await expect(matches).toHaveCount(0);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(matches.first()).toBeAttached();
});

test("a shared address with someone's own filters shows the operator every book", async ({
  page,
}) => {
  await serveSamples(page, "operator");
  await page.goto(APP_ORIGIN + "/library?progress=finished&tag=reread&status=acquired");
  await expect(page).toHaveURL(/\/library\?status=acquired$/);
  await expect(page.locator("[data-work-id]").first()).toBeVisible();
});

test("a Library row follows the listener's place as it changes", async ({ page }) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", undefined, (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  let finished = false;
  await page.route(/\/api\/library\/works\?/, async (route) => {
    if (!finished) return route.fallback();
    const url = new URL(route.request().url());
    const listed = answer("owner", "GET", url.pathname, null, undefined, url.search)!.json as {
      works: { id: string }[];
    };
    return route.fulfill({
      json: {
        ...listed,
        works: listed.works.map((work) =>
          work.id === "w-dracula"
            ? { ...work, listening: { is_finished: true, is_started: true } }
            : work,
        ),
      },
    });
  });
  await openLibraryList(page);
  const row = page.locator('[data-work-id="w-dracula"]');
  await expect(row.getByText("9 h 5 min left").filter({ visible: true })).toHaveCount(1);
  await expect.poll(() => Boolean(live)).toBe(true);
  finished = true;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["playback"] }));
  await expect(row.getByText("Finished").filter({ visible: true })).toHaveCount(1);
});

test("the Not started shelf drops a book once the listener starts it", async ({ page }) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", undefined, (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  let started = false;
  await page.route(/\/api\/library\/works\?/, (route) => {
    const filters = new URL(route.request().url()).searchParams.get("filters");
    if (!started || !filters?.includes("not_started")) return route.fallback();
    return route.fulfill({ json: { works: [], total: 0 } });
  });
  await page.goto(APP_ORIGIN + "/library");
  const shelf = page.getByRole("region", { name: "Not started" });
  await expect(shelf).toBeVisible();
  await expect.poll(() => Boolean(live)).toBe(true);
  started = true;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["playback"] }));
  await expect(shelf).toHaveCount(0);
});

test("a shelf of any books follows the listener's place as it changes", async ({ page }) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", undefined, (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  let finished = false;
  await page.route(/\/api\/library\/works\?/, (route) => {
    const url = new URL(route.request().url());
    if (!finished || url.searchParams.has("filters")) return route.fallback();
    const listed = answer("owner", "GET", url.pathname, null, undefined, url.search)!.json as {
      works: { id: string }[];
    };
    const listening = { is_finished: true, is_started: true };
    return route.fulfill({
      json: { ...listed, works: listed.works.map((work) => ({ ...work, listening })) },
    });
  });
  await page.goto(APP_ORIGIN + "/library");
  const shelf = page.getByRole("region", { name: "Recently added" });
  await expect(shelf).toBeVisible();
  // One sample is finished already; the rest are not.
  await expect(shelf.getByText("Finished")).toHaveCount(1);
  await expect.poll(() => Boolean(live)).toBe(true);
  finished = true;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["playback"] }));
  await expect(shelf.getByText("Finished").nth(1)).toBeVisible();
});

test("a list filtered by progress is read again when the listener starts a book", async ({
  page,
}) => {
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", undefined, (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  let started = false;
  await page.route(/\/api\/library\/works\?/, (route) =>
    started ? route.fulfill({ json: { works: [], total: 0 } }) : route.fallback(),
  );
  await page.goto(APP_ORIGIN + "/library?progress=not_started");
  await expect(page.locator("[data-work-id]").first()).toBeVisible();
  await expect.poll(() => Boolean(live)).toBe(true);
  started = true;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["playback"] }));
  await expect(page.getByText("No books match this view.")).toBeVisible();
});

test("the Library's search, filters and order survive a reload", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/library");
  await page.getByRole("button", { name: "See all of Recently added" }).click();
  await expect(page).toHaveURL(/\?sort=added&show=all$/);
  await pickStage(page, "Finished");
  await page.getByRole("searchbox", { name: "Search the library" }).fill("moby");
  await expect(page).toHaveURL(/\?q=moby&progress=finished&sort=added&show=all$/);
  const asked = page.waitForRequest((request) => {
    const url = new URL(request.url());
    return url.pathname === "/api/library/works" && url.searchParams.get("q") === "moby";
  });
  await page.reload();
  const query = new URL((await asked).url()).searchParams;
  expect(JSON.parse(query.get("filters") ?? "{}")).toEqual({ progress: ["finished"] });
  await expect(page.getByRole("searchbox", { name: "Search the library" })).toHaveValue("moby");
  await page.getByRole("button", { name: "Back to shelves" }).click();
  await expect(page).toHaveURL(/\/library$/);
});

test("a tap on a cover's corner opens the book where there is no pointer", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/library");
  const cover = page
    .locator("[data-work-id]")
    .getByRole("button", { name: "Open details for Dracula" })
    .first();
  await cover.scrollIntoViewIfNeeded();
  const touch = await page.evaluate(() => window.matchMedia("(hover: none)").matches);
  const play = page.locator("[data-work-id]").getByRole("button", { name: "Play Dracula" });
  if (!touch) {
    await cover.hover();
    await expect(play).toBeVisible();
    return;
  }
  await expect(play).toBeHidden();
  const box = (await cover.boundingBox())!;
  await page.touchscreen.tap(box.x + box.width - 24, box.y + box.height - 24);
  await expect(page.getByRole("heading", { name: "Dracula", level: 1 })).toBeVisible();
});

for (const change of ["a sign-out", "an ended elevation"] as const) {
  test(`${change} that leaves nobody signed in takes the other tabs to the sign-in page`, async ({
    page,
    context,
  }) => {
    const other = await context.newPage();
    let signedOut = false;
    for (const tab of [page, other]) {
      await serveSamples(tab, "owner");
      let dropped = false;
      await tab.route("**/api/auth/me", async (route) => {
        if (!signedOut) return route.fallback();
        // A connection that drops is asked again, not taken as an answer.
        if (!dropped) {
          dropped = true;
          return route.abort();
        }
        const me = answer("signed-out", "GET", "/api/auth/me", null);
        await route.fulfill({ status: me?.status ?? 200, json: me?.json });
      });
      await tab.route("**/api/auth/logout", async (route) => {
        signedOut = true;
        await route.fulfill({ json: { ok: true } });
      });
      await tab.goto(APP_ORIGIN + "/wishlist");
      await expect(accountMenu(tab)).toBeVisible();
    }
    if (change === "an ended elevation") {
      // What `endElevation` sends once the library has ended it.
      signedOut = true;
      await page.evaluate(() => new BroadcastChannel("bookclerk.session").postMessage("elevation"));
    } else {
      await openAccountMenu(page);
      await page.getByRole("button", { name: "Sign out" }).click();
    }
    for (const tab of [page, other]) {
      await expect(accountMenu(tab)).toHaveCount(0);
      await expect(tab.getByLabel("Password", { exact: true })).toBeVisible();
    }
  });
}

test("a sign-out the library did not confirm keeps the page and says so", async ({ page }) => {
  await serveSamples(page, "owner");
  let up = false;
  await page.route("**/api/auth/logout", (route) =>
    up ? route.fulfill({ json: { ok: true } }) : route.fulfill({ status: 502, body: "" }),
  );
  await page.goto(APP_ORIGIN + "/wishlist");
  const signOut = async (): Promise<void> => {
    await openAccountMenu(page);
    await page.getByRole("button", { name: "Sign out" }).click();
  };
  await signOut();
  await expect(page.getByRole("alert")).toContainText("you may still be signed in");
  await expect(page).toHaveURL(/\/wishlist$/);
  up = true;
  await signOut();
  await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
});

test("the account menu closes on Escape, a press outside and a chosen page", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/wishlist");
  const signOut = page.getByRole("button", { name: "Sign out" });
  await openAccountMenu(page);
  await expect(accountMenu(page)).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("Escape");
  await expect(signOut).toHaveCount(0);
  await expect(accountMenu(page)).toBeFocused();

  await openAccountMenu(page);
  await page.getByRole("heading", { name: "Your wishlist" }).click({ position: { x: 5, y: 5 } });
  await expect(signOut).toHaveCount(0);

  await openAccountMenu(page);
  await page.getByRole("link", { name: "My taste" }).click();
  await expect(signOut).toHaveCount(0);
  await expect(page).toHaveURL(/\/taste$/);
  // My taste is reached from Discover, so its link stays marked.
  const discover = page.getByRole("navigation", { name: "Main" }).getByText("Discover");
  await expect(discover).toHaveAttribute("aria-current", "true");
  await page.getByRole("navigation", { name: "Main" }).getByText("Library").click();
  await expect(page).toHaveURL(/\/library$/);
});

test("an appearance picked in the account menu is saved, and says so when it is not", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  let up = true;
  const saved: unknown[] = [];
  await page.route("**/api/preferences", (route) => {
    if (route.request().method() !== "PATCH") return route.fallback();
    if (!up) return route.fulfill({ status: 503, json: { error: "unavailable" } });
    saved.push(route.request().postDataJSON());
    const sample = answer("owner", "GET", "/api/preferences", null)!.json as object;
    return route.fulfill({ json: { ...sample, theme: "dark" } });
  });
  await page.goto(APP_ORIGIN + "/wishlist");
  await openAccountMenu(page);
  await page.getByRole("radio", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveClass(/dark/);
  await expect.poll(() => saved).toEqual([{ theme: "dark" }]);
  await expect(page.getByRole("alert")).toHaveCount(0);
  up = false;
  await page.getByRole("radio", { name: "Light" }).click();
  await expect(page.locator("html")).not.toHaveClass(/dark/);
  await expect(page.getByRole("alert")).toContainText("could not be saved");
});

test("a second appearance waits for the first to be saved", async ({ page }) => {
  await serveSamples(page, "owner");
  const saved: unknown[] = [];
  let answerFirst = (): void => {};
  const held = new Promise<void>((resolve) => (answerFirst = resolve));
  await page.route("**/api/preferences", async (route) => {
    if (route.request().method() !== "PATCH") return route.fallback();
    saved.push(route.request().postDataJSON());
    if (saved.length === 1) await held;
    const sample = answer("owner", "GET", "/api/preferences", null)!.json as object;
    return route.fulfill({ json: { ...sample, ...(route.request().postDataJSON() as object) } });
  });
  await page.goto(APP_ORIGIN + "/wishlist");
  await openAccountMenu(page);
  await page.getByRole("radio", { name: "Dark" }).click();
  await expect.poll(() => saved).toEqual([{ theme: "dark" }]);
  await page.getByRole("radio", { name: "Light" }).click();
  await expect(page.locator("html")).not.toHaveClass(/dark/);
  // The page's own requests have settled, and the second save has not gone.
  await page.waitForTimeout(SETTLE_MS);
  expect(saved).toEqual([{ theme: "dark" }]);
  answerFirst();
  await expect.poll(() => saved).toEqual([{ theme: "dark" }, { theme: "light" }]);
  await expect(page.getByRole("alert")).toHaveCount(0);
});

for (const path of ["/join/approve", "/clerk/approve", "/apps/approve"]) {
  test(`${path} says so when the library did not confirm a sign-out`, async ({ page }) => {
    await serveSamples(page, "owner");
    await page.route("**/api/auth/logout", (route) => route.abort());
    await page.goto(`${APP_ORIGIN}${path}?client_id=c&state=s1&code_challenge=c1`);
    await page.getByRole("button", { name: /Sign out/ }).click();
    await expect(page.getByRole("alert")).toContainText("you may still be signed in");

    // A session that ended meanwhile is no failure: someone else can sign in.
    await page.unroute("**/api/auth/logout");
    await page.route("**/api/auth/logout", (route) => route.fulfill({ status: 401, body: "" }));
    await page.route("**/api/portal/logout", (route) => route.fulfill({ json: { ok: true } }));
    await page.getByRole("button", { name: /Sign out/ }).click();
    await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
  });
}

test("an outside account is linked once, and its address is forgotten", async ({ page }) => {
  await serveSamples(page, "owner");
  const confirmed: unknown[] = [];
  let refuse = true;
  await page.route("**/api/me/connected-services/confirm", (route) => {
    confirmed.push(route.request().postDataJSON());
    return refuse
      ? route.fulfill({ status: 500, json: { error: "the library could not be read or changed" } })
      : route.fulfill({ status: 204, body: "" });
  });
  await page.goto(APP_ORIGIN + "/connected-services/approve#sample-token");
  await page.getByRole("button", { name: "Link account" }).click();
  await expect(page.getByRole("alert")).toContainText("could not be read or changed");
  refuse = false;
  await page.getByRole("button", { name: "Link account" }).click();
  await expect(page.getByRole("heading", { name: "@robin on Discord is linked" })).toBeVisible();
  expect(confirmed).toEqual([{ token: "sample-token" }, { token: "sample-token" }]);
  expect(new URL(page.url()).hash).toBe("");
});

test("an address that asks for nothing says so", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.route("**/api/me/connected-services/pending", (route) =>
    route.fulfill({ status: 404, json: { error: "this address was used" } }),
  );
  await page.goto(APP_ORIGIN + "/connected-services/approve#old-token");
  await expect(page.getByText("this address was used")).toBeVisible();
  await page.goto(APP_ORIGIN + "/connected-services/approve");
  await expect(page.getByText("This address is not valid.")).toBeVisible();
  await page.getByRole("button", { name: "Open settings" }).click();
  await expect(page.getByRole("heading", { name: "Devices and apps", exact: true })).toBeVisible();
});

test("a code links an outside account, and leaves the page once used", async ({ page }) => {
  await serveSamples(page, "owner", "connected-services");
  const account = {
    plugin_key: "platform:bookclerk/discord-bot",
    plugin_name: "Discord bot",
    external_id: "42",
    label: "@robin-two on Discord",
    linked_at: "2026-12-23T18:04:05+00:00",
  };
  let refuse = true;
  await page.route("**/api/me/connected-services/code", async (route) => {
    expect(route.request().postDataJSON()).toEqual({ plugin_key: account.plugin_key });
    if (refuse) {
      await route.fulfill({
        status: 429,
        json: { error: "a code was made a moment ago; try again in a few seconds" },
      });
      return;
    }
    const expires = await page.evaluate(() => new Date(Date.now() + 600_000).toISOString());
    await route.fulfill({ json: { code: "7K3M-9QXT", expires_at: expires } });
  });
  await page.goto(APP_ORIGIN + "/settings/devices");
  await page.getByRole("button", { name: "Get a code: Link Discord" }).click();
  await expect(page.getByRole("alert")).toContainText("a moment ago");
  refuse = false;
  await page.getByRole("button", { name: "Get a code: Link Discord" }).click();
  await expect(page.getByText("7K3M-9QXT")).toBeVisible();
  await expect(page.getByText("In Discord, type /link and the code.")).toBeVisible();
  // The plugin used the code up.
  await page.route("**/api/me/connected-services", (route) =>
    route.fulfill({ json: { offers: [], accounts: [account], changes: [] } }),
  );
  await expect(page.getByText("@robin-two on Discord is linked to you.")).toBeVisible({
    timeout: 15_000,
  });
  await expect(page.getByText("7K3M-9QXT")).toHaveCount(0);
});

test("an operator connects a place to the library by a code", async ({ page }) => {
  await serveSamples(page, "operator", "connected-services");
  await page.route("**/api/plugins/link-codes", async (route) => {
    if (route.request().method() === "GET") return route.fallback();
    expect(route.request().postDataJSON()).toEqual({ plugin_key: "s3" });
    const past = await page.evaluate(() => new Date(Date.now() - 1000).toISOString());
    await route.fulfill({ json: { code: "7K3M-9QXT", expires_at: past } });
  });
  await page.goto(APP_ORIGIN + "/settings/plugins/s3");
  await page.getByRole("button", { name: "Get a code: Connect a chat server" }).click();
  await expect(page.getByText("This code has expired. Get a new one.")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Get a new code/ })).toBeVisible();
});

test("a removed outside account leaves the list", async ({ page }) => {
  await serveSamples(page, "owner", "connected-services");
  let removed: unknown = null;
  await page.route("**/api/me/connected-services/remove", (route) => {
    removed = route.request().postDataJSON();
    return route.fulfill({ status: 204, body: "" });
  });
  await page.goto(APP_ORIGIN + "/settings/devices");
  await page.getByRole("button", { name: "Remove @robin on Discord" }).click();
  await expect(page.getByText("@robin on Discord is no longer linked to you.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Remove @robin on Discord" })).toHaveCount(0);
  expect(removed).toEqual({
    plugin_key: "platform:bookclerk/discord-bot",
    external_id: "80351110224678912",
  });
});

test("a patron asks to be told of sales of books recommended to them", async ({ page }) => {
  await serveSamples(page, "owner", "notifications-none");
  const sent: unknown[] = [];
  await page.route("**/api/me/notifications/choices/*", (route) => {
    sent.push([route.request().url().split("/").at(-1), route.request().postDataJSON()]);
    return route.fulfill({ status: 204, body: "" });
  });
  await page.goto(APP_ORIGIN + "/settings/notifications");
  await settingsRow("Books recommended to you are on sale")(page);
  const form = page.getByRole("form", { name: "Books recommended to you are on sale" });
  await expect(form.getByRole("button", { name: "Save" })).toBeDisabled();
  await form.getByLabel("In the bell, once a day at most").check();
  await form.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Saved.", { exact: true })).toBeVisible();
  expect(sent).toEqual([["recommended_price_drop", { enabled: true, destination_ids: [] }]]);
});

test("a patron sets the price a wish waits for", async ({ page }) => {
  await serveSamples(page, "owner");
  const sent: unknown[] = [];
  await page.route("**/api/wishlist/*/target-price", (route) => {
    sent.push([route.request().method(), route.request().postDataJSON()]);
    return route.fulfill({ status: 204, body: "" });
  });
  await page.goto(APP_ORIGIN + "/wishlist");
  const dialog = page.getByRole("dialog", { name: "Tell me at a price" });
  // The first tile is the one on sale.
  const ask = page.getByRole("button", { name: /^Tell me at a price/ });
  await expect(page.getByText("$4.99 at Echo, usually $12.99")).toBeVisible();
  await ask.first().click();
  await dialog.getByLabel("Price in USD").fill("cheap");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("Enter a price, such as 5 or 4.99.");
  await dialog.getByLabel("Price in USD").fill("3.50");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText("Waiting for $5.00")).toBeVisible();
  const waiting = page.getByRole("listitem").filter({ hasText: "Waiting for $5.00" });
  await waiting.getByRole("button", { name: /^Tell me at a price/ }).click();
  await dialog.getByRole("button", { name: "Forget $5.00" }).click();
  await expect(dialog).toHaveCount(0);
  expect(sent).toEqual([
    ["PUT", { price_cents: 350, currency: "USD" }],
    ["DELETE", null],
  ]);
});

test("a patron adds a webhook and picks what it gets", async ({ page }) => {
  await serveSamples(page, "owner", "notifications");
  const sent: { method: string; path: string; body: unknown }[] = [];
  await page.route("**/api/me/notifications/**", (route) => {
    const request = route.request();
    // The bell reads the inbox; only what the page writes counts here.
    if (request.method() === "GET") return route.fallback();
    sent.push({
      method: request.method(),
      path: new URL(request.url()).pathname,
      body: request.postDataJSON(),
    });
    return request.method() === "POST"
      ? route.fulfill({ status: 201, json: {} })
      : route.fulfill({ status: 204, body: "" });
  });
  await page.goto(APP_ORIGIN + "/settings/notifications");
  await settingsRow("Add a place")(page);
  const add = page.getByRole("form", { name: "Add a place" });
  const link = add.getByLabel("Webhook link");
  await expect(link).toHaveAttribute("type", "password");
  // The browser asks for the link before anything is sent.
  await add.getByRole("button", { name: "Add", exact: true }).click();
  expect(sent).toEqual([]);
  await link.fill("https://discord.com/api/webhooks/1/not-a-real-webhook-token");
  await add.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByText("Added. Choose below what it gets.")).toBeVisible();
  await expect(link).toHaveValue("");

  await settingsRow("New books in the library")(page);
  const books = page.getByRole("form", { name: "New books in the library" });
  await expect(books.getByRole("button", { name: "Save" })).toBeDisabled();
  await books.getByLabel("Discord webhook …5512").uncheck();
  await books.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Saved.", { exact: true })).toBeVisible();
  await books.getByRole("button", { name: "Use the library's choice" }).click();
  await expect(page.getByText("The library's own choice applies again.")).toBeVisible();
  await settingsRow("Discord webhook …5512")(page);
  await page.getByRole("button", { name: "Remove Discord webhook …5512" }).click();
  await expect(page.getByText("Discord webhook …5512 was removed.")).toBeVisible();
  expect(sent).toEqual([
    {
      method: "POST",
      path: "/api/me/notifications/destinations",
      body: {
        plugin_instance_id: "discord-1",
        address: { webhook_url: "https://discord.com/api/webhooks/1/not-a-real-webhook-token" },
      },
    },
    {
      method: "PUT",
      path: "/api/me/notifications/choices/new_books",
      body: { enabled: false, destination_ids: [] },
    },
    { method: "DELETE", path: "/api/me/notifications/choices/new_books", body: null },
    { method: "DELETE", path: "/api/me/notifications/destinations/own-discord", body: null },
  ]);
});

test("an administrator tests a channel, routes to it and limits an offer by role", async ({
  page,
}) => {
  await serveSamples(page, "owner", "notifications");
  const sent: { path: string; body: unknown }[] = [];
  let looked = 0;
  await page.route("**/api/notifications/deliveries?*destination_id=*", (route) => {
    looked += 1;
    const state = looked < 2 ? "pending" : "failed";
    return route.fulfill({
      json: { deliveries: [{ id: "test-1", state, reason: "the webhook was deleted." }] },
    });
  });
  await page.route("**/api/notifications/**", (route) => {
    const request = route.request();
    if (request.method() === "GET") return route.fallback();
    const path = new URL(request.url()).pathname;
    sent.push({ path, body: request.postDataJSON() });
    return path.endsWith("/test")
      ? route.fulfill({ status: 202, json: { notification_id: "n", delivery_id: "test-1" } })
      : route.fulfill({ status: 204, body: "" });
  });
  await page.goto(APP_ORIGIN + "/settings/channels");
  await expect(page.getByText("Treasure Island was added")).toBeVisible();

  await settingsRow("Book club")(page);
  await page.getByRole("button", { name: "Send a test" }).filter({ visible: true }).click();
  await expect(page.getByText("Test on its way to Book club.")).toBeVisible();
  await expect(
    page.getByText("The test did not reach Book club. The webhook was deleted."),
  ).toBeVisible({ timeout: 15_000 });

  await settingsRow("A job failed")(page);
  const job = page.getByRole("form", { name: "A job failed for good" });
  await job.getByLabel("Book club").check();
  await job.getByLabel("How urgent, for Book club").selectOption("critical");
  await job.getByLabel("Staff mail", { exact: true }).uncheck();
  await job.getByRole("button", { name: "Save" }).click();
  await expect(page.getByText("Saved.", { exact: true })).toBeVisible();

  await settingsRow("Failed jobs and expired")(page);
  const staff = page.getByRole("form", { name: "Failed jobs and expired store sign-ins" });
  await staff.getByLabel("Discord webhook", { exact: true }).check();
  const who = staff.getByLabel("Who may, for Discord webhook");
  // Alerts about the server are never offered to Members.
  await expect(who.getByRole("option")).toHaveText(["Administrators and Owners", "Owners only"]);
  await who.selectOption("owner");
  await staff.getByLabel("On from the start").check();
  await staff.getByRole("button", { name: "Save" }).click();
  await expect.poll(() => sent.length).toBe(3);
  expect(sent).toEqual([
    { path: "/api/notifications/channels/channel-books/test", body: {} },
    {
      path: "/api/notifications/routes/job_failed",
      body: {
        routes: [
          { destination_id: "in-app", min_severity: "warning" },
          { destination_id: "channel-books", min_severity: "critical" },
        ],
      },
    },
    {
      path: "/api/notifications/offers/staff_alerts",
      body: {
        offers: [{ plugin_instance_id: "discord-1", default_on: true, min_role: "owner" }],
      },
    },
  ]);
});

test("an older session check cannot undo a newer elevation change", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/wishlist");
  const signedIn = accountMenu(page);
  await expect(signedIn).toBeVisible();
  const held: Route[] = [];
  await page.route("**/api/auth/me", (route) => {
    held.push(route);
  });
  await page.evaluate(() => {
    const other = new BroadcastChannel("bookclerk.session");
    other.postMessage("elevation");
    other.postMessage("elevation");
  });
  await expect.poll(() => held.length).toBe(2);
  // The newer check answers first; the older one says nobody is signed in.
  await held[1].fallback();
  await page.waitForTimeout(300);
  const stale = answer("signed-out", "GET", "/api/auth/me", null);
  await held[0].fulfill({ status: stale?.status ?? 200, json: stale?.json });
  await page.waitForTimeout(300);
  await expect(signedIn).toBeVisible();
});

test("an Owner retries a failed linked read and reconciles even on a healthy socket", async ({
  page,
}) => {
  await serveSamples(page, "owner", "window", (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
  });
  await page.clock.install();
  let pages = 0;
  let revoked = false;
  await page.route("**/api/config/join/window?**", async (route) => {
    if (new URL(route.request().url()).searchParams.has("work_ids")) return route.fallback();
    if (++pages === 1) return route.fulfill({ status: 503, json: { error: "unavailable" } });
    if (revoked) return route.fulfill({ status: 403, json: { error: "revoked" } });
    await route.fallback();
  });
  await openLibraryList(page);
  const retry = page.getByRole("button", { name: "Try again" });
  await expect(retry).toBeVisible();
  await page.clock.fastForward(61_000);
  await expect(page.getByText("Emma", { exact: true })).toBeVisible();
  await expect(retry).toHaveCount(0);
  revoked = true;
  await page.clock.fastForward(240_000);
  expect(pages).toBe(2);
  // Owner sockets do not receive the libraries topic, including on revocation.
  await page.clock.fastForward(61_000);
  await expect(page.getByText("Emma", { exact: true })).toHaveCount(0);
  expect(pages).toBe(3);
});

test("an Owner background refresh keeps the linked pages already loaded", async ({ page }) => {
  // Keep the sentinel in view so the second linked page loads.
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 1800 });
  await serveSamples(page, "owner", "window", (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
  });
  await page.clock.install();
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const example = sample.books.find((entry) => !entry.work_id)!;
  const books = Array.from({ length: 80 }, (_, i) => {
    const title = "Shelf " + String(i).padStart(2, "0");
    return { ...example, key: title, editions: [{ ...example.editions[0], title }] };
  });
  const limits: number[] = [];
  await page.route("**/api/config/join/window?**", (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (params.has("work_ids")) return route.fulfill({ json: { ...sample, books: [] } });
    const start = Number(params.get("after")) || 0;
    const limit = Number(params.get("limit"));
    if (start === 0) limits.push(limit);
    return route.fulfill({
      json: {
        ...sample,
        books: books
          .slice(start, start + limit)
          .map((book) =>
            limit === 80 && book.key === "Shelf 79"
              ? { ...book, editions: [{ ...book.editions[0], title: "Shelf 79 refreshed" }] }
              : book,
          ),
        next_cursor: start + limit < books.length ? String(start + limit) : undefined,
      },
    });
  });
  await openLibraryList(page);
  await openFilters(page);
  await libraryPlace(page, "other").check();
  await closeFilters(page);
  const last = page.getByText("Shelf 79", { exact: true });
  await page.getByText("Shelf 39", { exact: true }).scrollIntoViewIfNeeded();
  await expect(last).toHaveCount(1);
  // Owner sockets omit the libraries topic, so the session reconciles every five minutes.
  await page.clock.fastForward(300_001);
  await expect.poll(() => limits.at(-1)).toBe(80);
  await expect(page.getByText("Shelf 79 refreshed", { exact: true })).toHaveCount(1);
  await expect(last).toHaveCount(0);
  await expect(page.getByText(/^Shelf \d{2}( refreshed)?$/)).toHaveCount(80);
});

test("an Owner's quiet poll preserves paginated linked books and drops stale tails on a revision change", async ({
  page,
}) => {
  await page.clock.install();
  await holdInitialSentinel(page);
  await serveSamples(page, "owner", "window");
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const linked = sample.books.find((book) => !book.work_id)!;
  const title = (i: number) => "Owner page book " + String(i).padStart(3, "0");
  const entry = (i: number) => ({
    ...linked,
    key: "linked:" + i,
    editions: [{ ...linked.editions[0], title: title(i) }],
  });
  const calls: string[] = [];
  let revision = 1;
  let overtakeReplay = false;
  let revoked = false;
  await page.route("**/api/config/join/window?**", (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (params.has("work_ids"))
      return route.fulfill({ json: { ...sample, books: [], revision: String(revision) } });
    const cursor = params.get("after");
    calls.push((cursor ?? "first") + ":" + params.get("limit"));
    if (overtakeReplay && cursor === "second") {
      revision = 4;
      overtakeReplay = false;
    }
    if (revoked) return route.fulfill({ status: 403 });
    const start = cursor === "third" ? 80 : cursor === "second" ? 40 : 0;
    const next = start === 0 ? "second" : start === 40 ? "third" : null;
    const books = Array.from({ length: start === 80 ? 1 : 40 }, (_, n) =>
      entry(start + n + (start > 0 || revision === 4 ? (revision - 1) * 100 : 0)),
    );
    return route.fulfill({
      json: { ...sample, books, revision: String(revision), next_cursor: next },
    });
  });
  await openLibraryList(page);
  const book = (i: number) => page.getByText(title(i), { exact: true });
  await expect(book(0)).toBeVisible();
  await page.evaluate(() => {
    document.body.dataset.checkSentinel = "true";
  });
  await book(39).scrollIntoViewIfNeeded();
  await waitForSentinelHit(page);
  await expect(book(79)).toHaveCount(1);
  await book(46).scrollIntoViewIfNeeded();
  const beforeY = await book(46).evaluate((el) => el.getBoundingClientRect().y);
  expect(calls).toEqual(["first:40", "second:40"]);
  calls.length = 0;
  await page.clock.fastForward(301_000);
  await expect.poll(() => calls).toEqual(["first:40"]);
  await page.waitForLoadState("networkidle");
  await expect(book(79)).toHaveCount(1);
  expect(await book(46).evaluate((el) => el.getBoundingClientRect().y)).toBeCloseTo(beforeY, 0);
  await book(79).scrollIntoViewIfNeeded();
  await expect(book(80)).toBeVisible();
  expect(calls).toEqual(["first:40", "third:40"]);
  // Page one has identical rows; only the cursor's underlying inventory changed.
  calls.length = 0;
  revision = 2;
  await page.clock.fastForward(301_000);
  await expect(book(180)).toHaveCount(1);
  expect(calls).toEqual(["first:40", "second:41", "third:40"]);
  await expect(book(80)).toHaveCount(0);
  await expect(book(79)).toHaveCount(0);
  await expect(book(0)).toHaveCount(1);
  // Another edit overtakes the second page during replay. The new first page
  // must replace the mixed range before another continuation can be shown.
  await page.evaluate(() => {
    delete document.body.dataset.checkSentinel;
  });
  calls.length = 0;
  revision = 3;
  overtakeReplay = true;
  await page.clock.fastForward(301_000);
  await expect(book(300)).toHaveCount(1);
  expect(calls).toEqual(["first:40", "second:41", "first:40"]);
  await expect(book(0)).toHaveCount(0);
  await expect(book(180)).toHaveCount(0);
  await expect(book(379)).toHaveCount(0);
  revoked = true;
  await page.clock.fastForward(301_000);
  await expect(book(300)).toHaveCount(0);
});

test("an operator refreshes linked books on live changes without idle polling", async ({
  page,
}) => {
  await page.clock.install();
  let live: WebSocketRoute | undefined;
  const { settled } = await serveSamples(page, "operator", "window", (socket) => {
    live = socket;
  });
  let revoked = false;
  let pages = 0;
  await page.route("**/api/config/join/window?**", async (route) => {
    if (new URL(route.request().url()).searchParams.has("work_ids")) return route.fallback();
    pages++;
    if (revoked) return route.fulfill({ status: 403, json: { error: "revoked" } });
    await route.fallback();
  });
  await openLibraryList(page);
  const book = page.getByText("Emma", { exact: true });
  await expect(book).toBeVisible();
  await expect.poll(() => Boolean(live)).toBe(true);
  // The hello asks for the list again, and the app rests after a refresh by how
  // long the page's clock says it took. So the clock moves only once that
  // refresh is answered: one still on its way would seem to take six minutes,
  // and hold back the refresh the live change asks for by ten seconds.
  await settled();
  const answered = page.waitForResponse(/\/api\/config\/join\/window\?(?!.*work_ids)/);
  live!.send(JSON.stringify({ v: 1, type: "hello", topics: ["libraries"] }));
  await (await answered).finished();
  await settled();
  const initial = pages;
  revoked = true;
  await page.clock.fastForward(360_000);
  await expect(book).toBeVisible();
  expect(pages).toBe(initial);
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await expect(book).toHaveCount(0);
  expect(pages).toBe(initial + 1);
});

test("linked Library pagination retains its cursor across a failed replacement", async ({
  page,
}) => {
  await holdInitialSentinel(page);
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", "window", (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
    live = socket;
  });
  let started!: () => void;
  const pending = new Promise<void>((resolve) => {
    started = resolve;
  });
  let release!: () => void;
  const paused = new Promise<void>((resolve) => {
    release = resolve;
  });
  const appends: string[] = [];
  let replacing = false;
  const path = "/api/config/join/window";
  const sample = answer("owner", "GET", path, null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const example = sample.books.find((entry) => entry.work_id === null)!;
  const entry = (title: string) => ({
    ...example,
    key: title,
    editions: [{ ...example.editions[0], title }],
  });
  await page.route("**/api/config/join/window?**", async (route) => {
    const params = new URL(route.request().url()).searchParams;
    if (params.has("work_ids")) return route.fulfill({ json: { ...sample, books: [] } });
    const after = params.get("after");
    if (after) {
      appends.push(after);
      return route.fulfill({ json: { ...sample, books: [entry("Second linked page")] } });
    }
    if (replacing) {
      started();
      await paused;
      return route.fulfill({ status: 503, json: { error: "unavailable" } });
    }
    const books = Array.from({ length: 40 }, (_, i) =>
      entry("Linked book " + String(i).padStart(2, "0")),
    );
    await route.fulfill({ json: { ...sample, books, next_cursor: "retained-page" } });
  });
  await openLibraryList(page);
  const first = page.getByText("Linked book 00", { exact: true });
  const last = page.getByText("Linked book 39", { exact: true });
  await expect(first).toBeVisible();
  replacing = true;
  await expect.poll(() => Boolean(live)).toBe(true);
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await pending;
  await page.evaluate(() => {
    document.body.dataset.checkSentinel = "true";
  });
  await last.scrollIntoViewIfNeeded();
  await waitForSentinelHit(page);
  await first.scrollIntoViewIfNeeded();
  expect(appends).toEqual([]);
  release();
  const retry = page.getByRole("button", { name: "Try again" });
  await expect(retry).toBeVisible();
  await last.scrollIntoViewIfNeeded();
  await expect(page.getByText("Second linked page", { exact: true })).toBeVisible();
  expect(appends).toEqual(["retained-page"]);
  await expect(retry).toHaveCount(1);
});

test("linked continuation retries retain earlier pages and visible attachments", async ({
  page,
}) => {
  // Keep the one local row and the sentinel in view through every continuation.
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 1800 });
  await page.clock.install();
  let live: WebSocketRoute | undefined;
  await serveSamples(page, "owner", "window", (socket) => {
    live = socket;
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
  });
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    libraries: { library_id: string; owner_origin: string }[];
    books: { work_id: string | null; editions: { library_id: string; owner_origin: string }[] }[];
  };
  const retained = {
    ...sample.libraries[0],
    library_id: "retained",
    owner_origin: "https://retained.example.net",
  };
  const libraries = [...sample.libraries, retained];
  const local = answer("owner", "GET", "/api/library/works")!.json as { works: object[] };
  await page.route("**/api/library/works?**", (route) =>
    route.fulfill({
      json: {
        works: [{ ...local.works[0], id: "local", title: "000 local book" }],
        next_cursor: null,
      },
    }),
  );
  const linked = sample.books.find((book) => !book.work_id)!;
  const remote = (title: string) => ({
    ...linked,
    key: title,
    editions: [{ ...linked.editions[0], title }],
  });
  let release!: () => void;
  const firstAppend = new Promise<void>((resolve) => {
    release = resolve;
  });
  let attachments = 0;
  let revoked = false;
  const pages: (string | null)[] = [];
  await page.route("**/api/config/join/window?**", async (route) => {
    const query = new URL(route.request().url()).searchParams;
    if (revoked) {
      const book = remote("Retained linked book");
      const books = query.has("work_ids")
        ? []
        : [
            {
              ...book,
              editions: [
                {
                  ...book.editions[0],
                  library_id: retained.library_id,
                  owner_origin: retained.owner_origin,
                },
              ],
            },
          ];
      return route.fulfill({ json: { ...sample, libraries: [retained], books } });
    }
    if (query.has("work_ids")) {
      if (++attachments > 1) return route.fulfill({ status: 503, json: { error: "unavailable" } });
      return route.fulfill({
        json: { ...sample, libraries, books: [{ ...linked, key: "work:local", work_id: "local" }] },
      });
    }
    const after = query.get("after");
    pages.push(after);
    if (after === "one") await firstAppend;
    if (after === "two" && pages.filter((cursor) => cursor === "two").length === 1) {
      return route.fulfill({ status: 503, json: { error: "unavailable" } });
    }
    const [title, next]: [string, string?] =
      after === "two"
        ? ["Third linked page", undefined]
        : after === "one"
          ? ["Second linked page", "two"]
          : ["First linked page", "one"];
    return route.fulfill({
      json: { ...sample, libraries, books: [remote(title)], next_cursor: next },
    });
  });
  await openLibraryList(page);
  const note = page.getByText("Also in ana.example.net");
  await expect(note).toBeVisible();
  release();
  const retry = page.getByRole("button", { name: "Try again" });
  await expect(retry).toBeVisible();
  await expect(note).toBeVisible();
  await page.clock.fastForward(61_000);
  for (const title of ["First linked page", "Second linked page", "Third linked page"]) {
    await expect(page.getByText(title, { exact: true })).toBeVisible();
  }
  await expect(note).toBeVisible();
  await expect(retry).toHaveCount(0);
  expect(attachments).toBe(1);
  expect(pages).toEqual([null, "one", "two", "two"]);
  revoked = true;
  live!.send(JSON.stringify({ v: 1, type: "changed", topics: ["libraries"] }));
  await expect(page.getByText("Retained linked book", { exact: true })).toBeVisible();
  await expect(note).toHaveCount(0);
  await expect(page.getByText(/^(First|Second|Third) linked page$/)).toHaveCount(0);
  await expect(page.getByText("000 local book", { exact: true })).toBeVisible();
});

test("visible attachment failures retry without replacing linked pages", async ({ page }) => {
  await page.setViewportSize({ width: page.viewportSize()!.width, height: 1800 });
  await page.clock.install();
  // Observe the application consuming its second error. At the next frame
  // the rejected request's catch/finally handlers have released the retry guard.
  await page.addInitScript(() => {
    const read = Response.prototype.text;
    Response.prototype.text = async function () {
      const body = await read.call(this);
      if (this.status === 503 && body.includes("Second attachment failure")) {
        requestAnimationFrame(() => {
          document.body.dataset.secondFailureRead = "true";
        });
      }
      return body;
    };
  });
  await serveSamples(page, "owner", "window", (socket) => {
    socket.send(JSON.stringify({ v: 1, type: "hello", topics: [] }));
  });
  const local = answer("owner", "GET", "/api/library/works")!.json as { works: object[] };
  await page.route(/\/api\/library\/works\?/, (route) =>
    route.fulfill({
      json: { works: [{ ...local.works[0], id: "local", title: "000 local" }], next_cursor: null },
    }),
  );
  const sample = answer("owner", "GET", "/api/config/join/window", null, "window")!.json as {
    books: { work_id: string | null; editions: object[] }[];
  };
  const remote = sample.books.find((book) => !book.work_id)!;
  let reads = 0;
  const pages: (string | null)[] = [];
  await page.route("**/api/config/join/window?**", async (route) => {
    const query = new URL(route.request().url()).searchParams;
    if (query.has("work_ids")) {
      expect(query.get("work_ids")).toBe("local");
      if (++reads < 3) {
        return route.fulfill({
          status: 503,
          json: { error: reads === 2 ? "Second attachment failure" : "unavailable" },
        });
      }
      return route.fulfill({
        json: { ...sample, books: [{ ...remote, key: "work:local", work_id: "local" }] },
      });
    }
    const after = query.get("after");
    pages.push(after);
    const title = after ? "Second linked page" : "First linked page";
    return route.fulfill({
      json: {
        ...sample,
        books: [{ ...remote, key: title, editions: [{ ...remote.editions[0], title }] }],
        next_cursor: after ? undefined : "next",
      },
    });
  });
  await openLibraryList(page);
  const retry = page.getByRole("button", { name: "Try again" });
  await expect(page.getByText("Second linked page", { exact: true })).toBeVisible();
  await expect(retry).toBeVisible();
  await page.clock.fastForward(61_000);
  await expect
    .poll(() => page.evaluate(() => document.body.dataset.secondFailureRead))
    .toBe("true");
  expect(reads).toBe(2);
  await retry.click();
  await expect(page.getByText("Also in ana.example.net")).toBeVisible();
  await expect(retry).toHaveCount(0);
  await page.clock.fastForward(180_000);
  expect(reads).toBe(3);
  expect(pages).toEqual([null, "next"]);
  await expect(page.getByText("Second linked page", { exact: true })).toBeVisible();
});

test("a store search is in the address: its text, order and filters", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/discover?q=stevenson&sort=price&owned=hide&genre=Classics");
  const box = page.getByRole("combobox", { name: "Search store catalogs" });
  const result = (name: string) => page.getByRole("button", { name, exact: true });
  await expect(box).toHaveValue("stevenson");
  await expect(page.getByLabel("Sort by")).toHaveValue("price");
  await expect(result("Kidnapped")).toBeVisible();
  // Held, so left out.
  await expect(result("Treasure Island")).toHaveCount(0);

  await openFilters(page);
  await page.getByRole("checkbox", { name: /^Hide books I have/ }).uncheck();
  await expect(page).not.toHaveURL(/owned=/);
  const done = page.getByRole("button", { name: /^Show \d+ results?/ });
  if (await done.isVisible()) await done.click();
  await expect(result("Treasure Island")).toBeVisible();
  // A held book plays from here; a touch screen has the button on its page.
  await expect(page.getByLabel("Play Treasure Island", { exact: true })).toHaveCount(1);

  // A book opens on its own page; Back finds the search as it was.
  await result("Kidnapped").click();
  await expect(page).toHaveURL(/\/books\//);
  await expect(page.getByRole("heading", { name: "Kidnapped", level: 1 })).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/q=stevenson/);
  await expect(result("Kidnapped")).toBeVisible();

  // Another text keeps the order and drops the genre of the old results.
  await box.fill("sea stories");
  await expect(page).toHaveURL(/q=sea\+stories&sort=price$/);

  await page.getByRole("link", { name: "Back to Discover" }).click();
  await expect(page).toHaveURL(/\/discover$/);
  await expect(box).toHaveValue("");
  expect(problems).toEqual([]);
});

test("a store search names the stores that did not answer, and asks again", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "owner");
  let silent = true;
  await page.route("**/api/discover/search?*", (route) => {
    const url = new URL(route.request().url());
    const sample = answer("owner", "GET", url.pathname)!.json as object;
    return route.fulfill({
      json: silent ? { ...sample, unanswered: ["graphicaudio"] } : sample,
    });
  });
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  await expect(page.getByRole("button", { name: "Kidnapped", exact: true })).toBeVisible();
  const missing = page.getByText("GraphicAudio did not answer.");
  await expect(missing).toBeVisible();
  silent = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(missing).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Kidnapped", exact: true })).toBeVisible();
  expect(problems).toEqual([]);
});

test("a series page's store book takes the lower price of a store that was late", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  await page.clock.install({ time: NOW_MS });
  const { problems } = await serveSamples(page, "owner");
  const offer = (source: string, price_cents: number) => ({
    source,
    product_id: `p-${source}`,
    price_cents,
    currency: "USD",
    price_label: `$${(price_cents / 100).toFixed(2)}`,
  });
  const [libro, chirp] = [offer("libro", 1299), offer("chirp", 899)];
  let rounds = 0;
  await page.route("**/api/discover/purchase-hints{,/batch}", (route) => {
    rounds += 1;
    const late = rounds === 1;
    const found = late
      ? { hints: [libro], best: libro, incomplete: true, unanswered: ["chirp"] }
      : { hints: [chirp, libro], best: chirp };
    const { queries } = route.request().postDataJSON() as { queries?: object[] };
    return route.fulfill({ json: queries ? { results: queries.map(() => found) } : found });
  });
  await page.goto(APP_ORIGIN + "/series/ser-sherlock-holmes?from=library");
  const book = page.getByRole("listitem").filter({ hasText: "The Sign of the Four" });
  await expect(book.getByText(/\$12\.99 on Libro\.fm/)).toBeVisible();
  await expect.poll(() => rounds).toBe(1);
  await page.clock.fastForward(2_001);
  await expect(book.getByText(/\$8\.99 on Chirp/)).toBeVisible();
  expect(problems).toEqual([]);
});

test("text still being typed survives a change of order", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.clock.install();
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  const box = page.getByRole("combobox", { name: "Search store catalogs" });
  await expect(page.getByRole("button", { name: "Kidnapped", exact: true })).toBeVisible();
  await page.clock.pauseAt(Date.now() + 3_600_000);
  await box.fill("sea stories");
  await page.getByLabel("Sort by").selectOption({ label: "Price" });
  await expect(page).toHaveURL(/q=stevenson&sort=price$/);
  await expect(box).toHaveValue("sea stories");
  await page.clock.runFor(1_000);
  await expect(page).toHaveURL(/q=sea\+stories&sort=price$/);
});

test("text typed just before a result is pressed is searched for behind its page", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  const box = page.getByRole("combobox", { name: "Search store catalogs" });
  const kidnapped = page.getByRole("button", { name: "Kidnapped", exact: true });
  await expect(kidnapped).toBeVisible();
  await box.fill("sea stories");
  await kidnapped.dispatchEvent("click");
  await expect(page).toHaveURL(/\/books\//);
  await page.goBack();
  await expect(page).toHaveURL(/\/discover\?q=sea\+stories$/);
  await expect(box).toHaveValue("sea stories");
});

test("text typed before Forward leaves the book's address alone", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  const box = page.getByRole("combobox", { name: "Search store catalogs" });
  await page.getByRole("button", { name: "Kidnapped", exact: true }).click();
  await expect(page).toHaveURL(/\/books\//);
  const book = page.url();
  await page.goBack();
  await expect(box).toHaveValue("stevenson");
  await page.clock.install();
  await box.fill("sea stories");
  await page.goForward();
  await expect(page).toHaveURL(book);
  await page.clock.runFor(2_000);
  await expect(page).toHaveURL(book);
});

test("a click in the search box keeps the quick results coming", async ({ page }) => {
  await serveSamples(page, "owner");
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  let begin = () => {};
  const started = new Promise<void>((resolve) => (begin = resolve));
  await page.route("**/api/discover/search?*", async (route) => {
    begin();
    await held;
    await route.fallback();
  });
  await page.goto(APP_ORIGIN + "/discover");
  const box = page.getByRole("combobox", { name: "Search store catalogs" });
  await box.fill("stevenson");
  await started;
  await box.click();
  release();
  const quick = page.getByRole("dialog", { name: "Quick results" });
  await expect(quick.getByText("Kidnapped")).toBeVisible();
});

test("a store search is ordered and filtered by the viewer's taste", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  const asked: URL[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.pathname === "/api/discover/search") asked.push(url);
  });
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  await expect(page.getByText("92% match with your taste")).toBeVisible();
  // One that came without a match gets it once the server has measured it.
  await expect(page.getByText("74% match with your taste")).toBeVisible();

  await page.getByLabel("Sort by").selectOption({ label: "For you" });
  await expect(page).toHaveURL(/[?&]sort=for_you/);
  await expect(page.getByRole("button", { name: /^Sort (ascending|descending)/ })).toHaveCount(0);
  await openFilters(page);
  await page.getByRole("checkbox", { name: /^80% or better/ }).check();
  await expect(page).toHaveURL(/[?&]match=80/);
  await expect.poll(() => asked.at(-1)?.searchParams.get("min_match")).toBe("80");
  expect(asked.at(-1)?.searchParams.get("sort")).toBe("for_you");
  expect(problems).toEqual([]);
});

test("the store search layout is saved for the patron", async ({ page }) => {
  await serveSamples(page, "owner");
  const saved: unknown[] = [];
  await page.route("**/api/preferences", (route) => {
    if (route.request().method() !== "PATCH") return route.fallback();
    saved.push(route.request().postDataJSON());
    const sample = answer("owner", "GET", "/api/preferences", null)!.json as object;
    return route.fulfill({ json: { ...sample, store_search_layout: "prices" } });
  });
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  await page.getByRole("button", { name: "Prices", exact: true }).click();
  await expect.poll(() => saved).toEqual([{ store_search_layout: "prices" }]);
  await expect(page.getByRole("link", { name: /^\$2\.99 at Chirp, the best price/ })).toBeVisible();
});

test("the price table shows a store only the price lookup found", async ({ page }) => {
  const { problems } = await serveSamples(page, "owner");
  await page.route("**/api/preferences", (route) => {
    const sample = answer("owner", "GET", "/api/preferences", null)!.json as object;
    return route.fulfill({ json: { ...sample, store_search_layout: "prices" } });
  });
  // The search finds nothing at Chirp; the lookups for its results do.
  await page.route(/\/api\/discover\/search\?/, (route) => {
    const sample = answer("owner", "GET", "/api/discover/search", null)!.json as {
      items: { sources: string[]; purchase_hints: object[]; store_editions: object[] }[];
    };
    const elsewhere = (from: { source?: string }) => from.source !== "chirp";
    const items = sample.items
      .map((hit) => ({
        ...hit,
        sources: hit.sources.filter((source) => source !== "chirp"),
        purchase_hints: hit.purchase_hints.filter(elsewhere),
        store_editions: hit.store_editions.filter(elsewhere),
      }))
      .filter((hit) => hit.sources.length > 0);
    return route.fulfill({ json: { ...sample, items } });
  });
  await page.goto(APP_ORIGIN + "/discover?q=stevenson");
  await expect(page.getByRole("link", { name: /^\$2\.99 at Chirp, the best price/ })).toBeVisible();
  // Stores picked in the filters stay the only ones compared.
  await page.goto(APP_ORIGIN + "/discover?q=stevenson&store=echo");
  await expect(page.getByRole("link", { name: /^\$7\.99 at echo/ })).toBeVisible();
  await expect(page.getByRole("link", { name: /at Chirp/ })).toHaveCount(0);
  expect(problems).toEqual([]);
});

test("a quick result the model had not read gets its match", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.route("**/api/discover/taste/matches", (route) => {
    const { books } = route.request().postDataJSON() as { books: { title: string }[] };
    const matches = books.map((book) => (book.title.includes("Full-Cast") ? 71 : null));
    return route.fulfill({ json: { matches, pending: false } });
  });
  await page.goto(APP_ORIGIN + "/discover");
  await page.getByRole("combobox", { name: "Search store catalogs" }).fill("stevenson");
  const quick = page.getByRole("dialog", { name: "Quick results" });
  await expect(quick.getByText("71% match with your taste")).toBeVisible();
  await expect(quick.getByText("92% match with your taste")).toBeVisible();
});

test("the quick results follow the arrow keys and close on Escape", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/discover");
  const box = page.getByRole("combobox", { name: "Search store catalogs" });
  const quick = page.getByRole("dialog", { name: "Quick results" });
  await box.fill("stevenson");
  await expect(quick.getByText("Kidnapped")).toBeVisible();
  await box.press("ArrowDown");
  await expect(quick.getByRole("button", { name: /^Treasure Island Robert/ })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(quick.getByRole("button", { name: /^Kidnapped/ })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(quick).toHaveCount(0);
  await expect(box).toBeFocused();
  // Down brings them back.
  await box.press("ArrowDown");
  await expect(quick.getByText("Kidnapped")).toBeVisible();
  await box.press("Enter");
  await expect(page).toHaveURL(/\/discover\?q=stevenson$/);
});

test("the Discover layout is saved for the patron", async ({ page }) => {
  await serveSamples(page, "owner");
  const saved: unknown[] = [];
  await page.route("**/api/preferences", (route) => {
    if (route.request().method() !== "PATCH") return route.fallback();
    saved.push(route.request().postDataJSON());
    const sample = answer("owner", "GET", "/api/preferences", null)!.json as object;
    return route.fulfill({ json: { ...sample, discover_layout: "shelves" } });
  });
  await page.goto(APP_ORIGIN + "/discover");
  const front = page.getByRole("region", { name: "Middlemarch" });
  await expect(front.getByRole("button", { name: "Open book" })).toBeVisible();
  // The book in front is not on its shelf a second time.
  await expect(page.getByRole("button", { name: "Middlemarch", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "Shelves", exact: true }).click();
  await expect.poll(() => saved).toEqual([{ discover_layout: "shelves" }]);
  await expect(front).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Middlemarch", exact: true })).toBeVisible();
});

test("a shelf's See all view keeps its order in the address", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/discover");
  await page
    .getByRole("button", { name: /^See all \d+ in Picked for you/ })
    .first()
    .click();
  const sort = page.getByLabel("Sort");
  await expect(sort).toHaveValue("best");
  await sort.selectOption("price");
  await expect(page).toHaveURL(/shelf=for-you&sort=price$/);
  await page.reload();
  await expect(sort).toHaveValue("price");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page).toHaveURL(/\/discover$/);
});

test("Discover's placeholder fills the window as its shelves do", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.route("**/api/discover/recommendations*", () => new Promise(() => {}));
  await page.goto(APP_ORIGIN + "/discover");
  await expect(page.getByText("Loading your shelves…")).toBeVisible();
  const placeholder = page.locator("[aria-busy=true]").last();
  const box = await placeholder.boundingBox();
  const size = page.viewportSize()!;
  expect(box!.y + box!.height).toBeGreaterThanOrEqual(size.height);
  const card = page.locator("[aria-busy=true] .aspect-square");
  const right = await card.evaluateAll((cards) =>
    Math.max(...cards.map((c) => c.getBoundingClientRect().right)),
  );
  expect(right).toBeGreaterThanOrEqual(size.width - 24);
});

test("a format's tab tells and does what is of that format alone", async ({ page }) => {
  const acquired: unknown[] = [];
  await serveSamples(page, "owner", "formats");
  await page.route("**/api/library/acquire", (route) => {
    acquired.push(route.request().postDataJSON());
    return route.fulfill({ status: 202, json: { job_id: "j-1" } });
  });
  await page.goto(APP_ORIGIN + "/library?format=ebook&show=all");
  const card = page.locator("[data-work-id=w-dracula]");
  await expect(card).toContainText("Acquired");
  // The recording is here and half heard; the eBook is not played.
  await expect(card.getByRole("button", { name: "Play Dracula" })).toHaveCount(0);
  await expect(card).not.toContainText("left");
  // A touch screen has these buttons in the list, not over a cover.
  await page.getByRole("button", { name: "List", exact: true }).click();
  await expect(card.getByRole("button", { name: "Play Dracula" })).toHaveCount(0);
  await page.getByRole("button", { name: "Acquire The Time Machine" }).click();
  await expect.poll(() => acquired).toEqual([{ editions: ["e-time-ebook"] }]);
});

test("a phone's formats make way for the lists while the page scrolls on", async ({ page }) => {
  test.skip(page.viewportSize()!.width >= 640, "the formats are beside the name");
  await serveSamples(page, "owner", "formats");
  await page.goto(APP_ORIGIN + "/library");
  const top = (name: string) =>
    page.getByRole("group", { name, exact: true }).evaluate((el) => el.getBoundingClientRect().top);
  const scroll = (to: number) =>
    page.locator("[data-page-scroll]").evaluate((el, y) => el.scrollTo(0, y), to);
  const bar = page.getByRole("heading", { name: "Library", level: 1 }).locator("..");
  await expect(page.getByRole("heading", { name: "All books" })).toBeAttached();
  const formats = await top("Format");
  // On through the books, the lists are where the formats were.
  await scroll(600);
  const under = await bar.evaluate((el) => el.getBoundingClientRect().bottom);
  // No book shows over the bar.
  const gap = await bar.evaluate(
    (el) =>
      el.getBoundingClientRect().top -
      el.closest("[data-page-scroll]")!.getBoundingClientRect().top,
  );
  expect(gap).toBeCloseTo(0, 0);
  await expect.poll(async () => Math.abs((await top("Show")) - under)).toBeLessThan(1);
  expect(await top("Format")).toBeLessThan(under - 40);
  // A little way back, and the formats are there again.
  await scroll(560);
  await expect.poll(async () => Math.abs((await top("Format")) - under)).toBeLessThan(1);
  expect(await top("Show")).toBeGreaterThan(under + 40);
  await scroll(900);
  await expect.poll(async () => Math.abs((await top("Show")) - under)).toBeLessThan(1);
  await scroll(0);
  await expect.poll(async () => Math.abs((await top("Format")) - formats)).toBeLessThan(1);
});

test("the Library offers what its formats have", async ({ page }) => {
  await serveSamples(page, "owner", "ebooks-only");
  await page.goto(APP_ORIGIN + "/library?browse=narrators&sort=length");
  const lists = page.getByRole("group", { name: "Show", exact: true });
  await expect(lists.getByRole("button")).toHaveText(["Titles", "Series", "Authors"]);
  await expect(page.getByRole("group", { name: "Format" })).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Recently added" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Continue listening" })).toHaveCount(0);
  await expect(page).toHaveURL(/\/library$/);
  await page.getByRole("button", { name: "List", exact: true }).click();
  const orders = page.getByRole("combobox", { name: "Sort by" });
  await expect(orders).toHaveValue("title");
  await expect(orders.getByRole("option", { name: "Duration" })).toHaveCount(0);
  // Finished says so of the book, whichever copy it was.
  await expect(page.locator("[data-work-id=w-hound]")).toContainText("Finished");
});

test("Back from a book finds the Library as it was", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/library?progress=not_finished&show=all");
  const opener = page.getByRole("button", { name: "Open details for Treasure Island" }).first();
  await opener.scrollIntoViewIfNeeded();
  const place = await opener.evaluate((el) => el.getBoundingClientRect().y);
  await opener.focus();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/books\/w-treasure\?from=library$/);
  await expect(page.getByRole("heading", { name: "Treasure Island", level: 1 })).toBeVisible();
  // The keyboard and a screen reader start at the book, not behind it.
  await expect(page.getByRole("main", { name: "Treasure Island" })).toBeFocused();
  await expect(opener).toBeHidden();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page).toHaveURL(/\/library\?progress=not_finished&show=all$/);
  await expect(opener).toBeFocused();
  expect(await opener.evaluate((el) => el.getBoundingClientRect().y)).toBeCloseTo(place, 0);
  // Forward to the book and Back again: still the same page, not read anew.
  await opener.evaluate((el) => (el.dataset.kept = "yes"));
  await page.goForward();
  await expect(page.getByRole("heading", { name: "Treasure Island", level: 1 })).toBeVisible();
  await page.goBack();
  await expect(opener).toBeFocused();
  await expect(opener).toHaveAttribute("data-kept", "yes");
  expect(await opener.evaluate((el) => el.getBoundingClientRect().y)).toBeCloseTo(place, 0);
});

test("a held book opened at its address shows the patron's wish for it", async ({ page }) => {
  await serveSamples(page, "owner");
  const [mine] = answer("owner", "GET", "/api/wishlist")!.json as object[];
  const wish = { ...mine, title: "The Hound", work_key: "h", work_id: "w-hound" };
  await page.route("**/api/wishlist", (route) =>
    route.fulfill({ json: [{ ...wish, store_editions: [] }] }),
  );
  await page.goto(APP_ORIGIN + "/books/w-hound?from=library");
  await expect(page.getByRole("main").getByText("On your wishlist")).toBeVisible();
  await expect(page.getByRole("button", { name: "Remove from wishlist" })).toBeVisible();
});

test("a wish made on a book's page shows on the narrator's page behind it", async ({ page }) => {
  await serveSamples(page, "owner");
  const [mine] = answer("owner", "GET", "/api/wishlist")!.json as object[];
  let wish: object | null = null;
  await page.route("**/api/wishlist", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: wish ? [wish] : [] });
    const sent = route.request().postDataJSON() as { store_editions?: unknown };
    wish = { ...mine, work_id: "", work_key: "", store_editions: sent.store_editions };
    return route.fulfill({ status: 201, json: wish });
  });
  await page.goto(APP_ORIGIN + "/people/ctb-theo-marsh");
  const main = page.getByRole("main");
  const card = main.getByRole("listitem").filter({ hasText: "Kidnapped" });
  await expect(card).toBeVisible();
  await expect(card).not.toContainText("On your wishlist");
  await card
    .getByRole("button", { name: /Kidnapped/ })
    .first()
    .click();
  await expect(page).toHaveURL(/\/books\//);
  await page.getByRole("button", { name: "Wishlist", exact: true }).click();
  await expect(page.getByRole("button", { name: "Remove from wishlist" })).toBeVisible();
  await page.goBack();
  await expect(card).toContainText("On your wishlist");
  // And on a later visit, with nothing changed on the page.
  await page.reload();
  await expect(card).toContainText("On your wishlist");
});

test("a search result beside another held edition opens its own recording", async ({ page }) => {
  await serveSamples(page, "owner");
  const found = answer("owner", "GET", "/api/discover/search")!.json as { items: object[] };
  const hit = {
    ...found.items[0],
    title: "The Hound, read anew",
    asin: "B0ANEW0001",
    in_library: "other_edition",
    library_work_id: "w-hound",
    store_editions: [{ source: "echo", product_id: "p-anew" }],
  };
  await page.route(/\/api\/discover\/search\?/, (route) =>
    route.fulfill({ json: { ...found, items: [hit] } }),
  );
  // The store no longer answers for it: what the search said stands.
  await page.route("**/api/store-books/echo/p-anew", (route) =>
    route.fulfill({ status: 404, json: { error: "not found" } }),
  );
  await page.goto(APP_ORIGIN + "/discover");
  const search = page.getByRole("combobox", { name: "Search store catalogs" });
  await search.fill("Hound");
  await search.press("Enter");
  await page.getByText("The Hound, read anew").first().click();
  await expect(page).toHaveURL(/\/books\/echo\/p-anew$/);
  const main = page.getByRole("main", { name: "The Hound, read anew" });
  await expect(main.getByText("B0ANEW0001")).toBeVisible();
  // The held edition's record is there too.
  await expect(main.getByRole("button", { name: "Add to shelf" })).toBeVisible();
});

test("a store search's names open their pages once the store's record is read", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  const found = answer("owner", "GET", "/api/discover/search")!.json as { items: object[] };
  const sample = answer("owner", "GET", "/api/store-books/echo/p-sign")!.json as { card: object };
  const hit = {
    ...found.items[0],
    title: "A new voyage",
    authors: "A.B. Newcomer",
    narrators: "Theo Marsh",
    in_library: null,
    library_work_id: null,
    work_id: null,
    store_editions: [{ source: "echo", product_id: "p-new" }],
  };
  await page.route(/\/api\/discover\/search\?/, (route) =>
    route.fulfill({ json: { ...found, items: [hit] } }),
  );
  let answerStore = () => {};
  const asked = new Promise<void>((resolve) => (answerStore = resolve));
  await page.route("**/api/store-books/echo/p-new", async (route) => {
    await asked;
    // The store spells the pressed name its own way.
    const card = { ...sample.card, ...hit, narrators: "Théo Marsh", work_id: "w-new" };
    await route.fulfill({ json: { held: false, recording_held: false, card } });
  });
  await page.route("**/api/works/w-new/entities", (route) =>
    route.fulfill({
      json: {
        series: [],
        authors: [{ id: "ctb-new", name: "A. B. Newcomer" }],
        narrators: [{ id: "ctb-theo-marsh", name: "Theo Marsh" }],
      },
    }),
  );
  await page.goto(APP_ORIGIN + "/discover");
  const search = page.getByRole("combobox", { name: "Search store catalogs" });
  await search.fill("voyage");
  await search.press("Enter");
  await page.getByText("A new voyage").first().click();
  const main = page.getByRole("main", { name: "A new voyage" });
  // Pressed before the store answered, the name waits for its page.
  await main.getByRole("button", { name: "Theo Marsh" }).first().click();
  await expect(page).toHaveURL(/\/books\/echo\/p-new$/);
  answerStore();
  await expect(page).toHaveURL(/\/people\/ctb-theo-marsh$/);
  // The page still leads to everything the stores have.
  await page.getByRole("link", { name: "Search the stores for more read by Theo Marsh" }).click();
  await expect(page).toHaveURL(/\/discover\?q=Theo\+Marsh&field=narrator&narrator=Theo\+Marsh$/);
  await page.goBack();
  await page.goBack();
  await expect(main.getByRole("link", { name: "A.B. Newcomer" }).first()).toHaveAttribute(
    "href",
    "/people/ctb-new",
  );
});

test("a wish on the taste radar shows its cover and opens its page", async ({ page }) => {
  await serveSamples(page, "owner");
  type Radar = { axes: { examples: object[] }[] };
  const radar = answer("owner", "POST", "/api/discover/taste/radar")!.json as Radar;
  const card = answer("owner", "GET", "/api/works/w-s0/card")!.json as {
    card: { cover_path: string };
  };
  const wish = {
    work_id: "w-s0",
    title: "Middlemarch",
    cover_path: card.card.cover_path,
    held: false,
    evidence: ["wished"],
  };
  const axes = radar.axes.map((axis) => ({ ...axis, examples: [wish] }));
  await page.route("**/api/discover/taste/radar", (route) =>
    route.fulfill({ json: { ...radar, axes } }),
  );
  await page.goto(APP_ORIGIN + "/books/w-hound");
  const taste = page.getByRole("region", { name: "How it fits your taste" });
  const book = taste.getByRole("button", { name: "Middlemarch", exact: true });
  await expect(book.locator("img").last()).toHaveAttribute(
    "src",
    new RegExp(`${card.card.cover_path}/\\d+$`),
  );
  await book.click();
  await expect(page).toHaveURL(/\/books\/w-s0$/);
  await expect(page.getByRole("heading", { name: "Middlemarch", level: 1 })).toBeVisible();
});

test("a book's chapters are those of the edition that plays", async ({ page }) => {
  await serveSamples(page, "owner");
  type Detail = { editions: { id: string }[] };
  type Played = { edition_id: string; chapters: object[] };
  const work = answer("owner", "GET", "/api/library/works/w-dracula")!.json as Detail;
  const [first] = work.editions;
  // A second narration, which the history names as the one heard last.
  await page.route("**/api/library/works/w-dracula", (route) =>
    route.fulfill({ json: { ...work, editions: [first, { ...first, id: "e-second" }] } }),
  );
  let asked = 0;
  await page.route("**/api/library/editions/e-second/playback", (route) => {
    asked += 1;
    const sample = answer("owner", "GET", `/api/library/editions/${first!.id}/playback`)!
      .json as Played;
    const chapters = sample.chapters.map((chapter) => ({ ...chapter, title: "Second reading" }));
    return route.fulfill({ json: { ...sample, edition_id: "e-second", chapters } });
  });
  await page.goto(APP_ORIGIN + "/library");
  await startPlaying(page);
  await page.route(/\/api\/playback\/progress(\?|$)/, (route) => {
    const sample = answer("owner", "GET", "/api/playback/progress")!.json as { items: object[] };
    const items = [{ ...sample.items[0], edition_id: "e-second" }];
    return route.fulfill({ json: { items, next_cursor: null } });
  });
  await page.getByRole("button", { name: "Open details for Dracula" }).first().click();
  const chapters = page.getByRole("region", { name: "Chapters" });
  await expect(chapters.getByText("The Castle")).toBeVisible();
  await expect(chapters.getByText("Second reading")).toHaveCount(0);
  expect(asked).toBeGreaterThan(0);
});

test("a dramatised edition can be wished for beside a held narration", async ({ page }) => {
  await serveSamples(page, "owner");
  const sample = answer("owner", "GET", "/api/store-books/echo/p-sign")!.json as { card: object };
  let recording_held = false;
  await page.route("**/api/store-books/echo/p-drama", (route) =>
    route.fulfill({
      json: {
        held: true,
        recording_held,
        card: {
          ...sample.card,
          title: "The Hound, dramatised",
          asin: null,
          isbn: null,
          work_id: "w-hound",
          store_editions: [{ source: "echo", product_id: "p-drama" }],
        },
      },
    }),
  );
  let wish: { asin?: string; isbn?: string; store_editions: object[] } | null = null;
  await page.route("**/api/wishlist", (route) => {
    if (route.request().method() === "POST") wish = route.request().postDataJSON();
    return route.fulfill({ json: [] });
  });
  const main = page.getByRole("main", { name: "The Hound, dramatised" });
  const button = main.getByRole("button", { name: "Wishlist", exact: true });
  await page.goto(APP_ORIGIN + "/books/echo/p-drama");
  // The held narration is there too: its own state can be edited.
  await expect(main.getByRole("button", { name: "Add to shelf" })).toBeVisible();
  await button.click();
  // The wish names the edition on the page, not the narration's numbers.
  await expect
    .poll(() => wish?.store_editions)
    .toEqual([{ source: "echo", product_id: "p-drama" }]);
  expect(wish).not.toHaveProperty("asin");
  expect(wish).not.toHaveProperty("isbn");
  recording_held = true;
  await page.reload();
  await expect(main.getByRole("button", { name: "Add to shelf" })).toBeVisible();
  await expect(button).toHaveCount(0);
});

test("a store's sale, its credits and its price history are on a book's page", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/books/libro/p-sign");
  const main = page.getByRole("main", { name: "The Sign of the Four" });
  const offers = main.getByRole("region", { name: "Where to get it" });
  await expect(offers.getByText("$19.99")).toBeVisible();
  await expect(offers.getByText("or 1 credit")).toBeVisible();
  await expect(offers.getByText("Sale ends Jan 3")).toBeVisible();
  const history = main.getByRole("region", { name: "Price history", exact: true });
  await expect(history.getByText(/Lowest seen: \$4\.99 at .*, Jul 1, 2025\./)).toBeVisible();
  // The arrow keys read each change, the last day first.
  const chart = history.getByRole("group", { name: /^Price history/ });
  await chart.focus();
  await page.keyboard.press("ArrowLeft");
  await expect(chart.getByText("Nov 30, 2025").last()).toBeVisible();
  for (let i = 0; i < 3; i += 1) await page.keyboard.press("ArrowLeft");
  await expect(chart.getByText("Jul 1, 2025")).toBeVisible();
  await expect(chart.getByText(/\$4\.99/)).toBeVisible();
  await history.getByText("Show as a table").click();
  await expect(history.getByRole("row")).toHaveCount(5);
});

/** Serves a store of free books, whose book 47 the library holds as `held` says. */
async function serveFreeBook(page: Page, held: () => { work: boolean; recording: boolean }) {
  const list = answer("owner", "GET", "/api/portal/sources")!.json as { sources: object[] };
  const free = { ...list.sources[0], id: "free", name: "Free", auth: "none", open_titles: true };
  await page.route("**/api/portal/sources?*", (route) =>
    route.fulfill({ json: { sources: [...list.sources, free] } }),
  );
  const sample = answer("owner", "GET", "/api/store-books/echo/p-sign")!.json as { card: object };
  const card = {
    ...sample.card,
    title: "Emma",
    purchase_hints: [{ source: "free", product_id: "47", price_cents: 0, price_label: "Free" }],
    store_editions: [{ source: "free", product_id: "47" }],
  };
  await page.route("**/api/store-books/free/47", (route) =>
    route.fulfill({
      json: {
        held: held().work,
        recording_held: held().recording,
        card: { ...card, work_id: held().work ? "w-hound" : null },
      },
    }),
  );
}

test("a free book is added to the library from its page", async ({ page }) => {
  await serveSamples(page, "owner");
  let held = false;
  await serveFreeBook(page, () => ({ work: held, recording: held }));
  let taken: object | null = null;
  await page.route("**/api/store-books/take", (route) => {
    taken = route.request().postDataJSON() as object;
    held = true;
    return route.fulfill({ json: { work_id: "w-hound", job_id: "acquire-1" } });
  });
  await page.goto(APP_ORIGIN + "/books/free/47");
  const add = page.getByRole("button", { name: "Add to library" });
  await expect(add).toBeVisible();
  // The free book can still be wished for instead.
  await expect(page.getByRole("button", { name: "Wishlist", exact: true })).toBeVisible();
  await add.click();
  await expect.poll(() => taken).toEqual({ store: "free", product_id: "47" });
  // The page is now the library's record of it.
  await expect(page.getByRole("button", { name: "Add to shelf" })).toBeVisible();
  await expect(add).toHaveCount(0);
});

test("a free recording can be added beside another one the library has", async ({ page }) => {
  await serveSamples(page, "owner");
  await serveFreeBook(page, () => ({ work: true, recording: false }));
  await page.goto(APP_ORIGIN + "/books/free/47");
  await expect(page.getByRole("button", { name: "Add to library" })).toBeVisible();
});

test("a book's address opens it, and its links go on from there", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/books/w-hound?from=library");
  await expect(page.getByRole("heading", { name: /Baskervilles/, level: 1 })).toBeVisible();
  // The page scrolls inside the window; the window itself has nowhere to go.
  await expect(page.getByRole("heading", { name: "Ratings and reviews" })).toBeAttached();
  await expect
    .poll(() => page.evaluate(() => document.documentElement.scrollHeight - innerHeight))
    .toBeLessThanOrEqual(0);
  // Another book, opened from this one, goes back to it.
  await page
    .getByRole("button", { name: /^Dracula/ })
    .last()
    .click();
  await expect(page).toHaveURL(/\/books\/w-dracula\?from=library$/);
  await expect(page.getByRole("heading", { name: "Dracula", level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByRole("heading", { name: /Baskervilles/, level: 1 })).toBeVisible();
  // A genre lists the Library's books in it.
  await page.getByRole("button", { name: "Classics", exact: true }).click();
  await expect(page).toHaveURL(/\/library\?genre=classics$/);
  await expect(page.getByRole("heading", { name: /Baskervilles/, level: 1 })).toHaveCount(0);
  await page.goBack();
  // A name opens the person's page.
  await page.getByRole("link", { name: "Theo Marsh" }).first().click();
  await expect(page).toHaveURL(/\/people\/ctb-theo-marsh\?from=library$/);
  // Opened at its own address, Back leads to the view it names.
  await page.goto(APP_ORIGIN + "/books/w-hound?from=library");
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page).toHaveURL(/\/library$/);
});

test("Back twice from a book returns to the Library as it was searched", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/library?progress=not_finished&show=all");
  await page
    .getByRole("button", { name: /^Treasure Island/ })
    .last()
    .click();
  await page.getByRole("link", { name: "Wishlist", exact: true }).first().click();
  await expect(page).toHaveURL(/\/wishlist$/);
  await page.goBack();
  await expect(page.getByRole("heading", { name: "Treasure Island", level: 1 })).toBeVisible();
  const read = page.waitForRequest((r) => /\/library\/works\?.*not_finished/.test(r.url()));
  await page.goBack();
  await expect(page).toHaveURL(/\/library\?progress=not_finished&show=all$/);
  await read;
});

test("a wish taken back on Discover stays gone when the wishlist cannot be read again", async ({
  page,
}) => {
  await serveSamples(page, "owner");
  const mine = answer("owner", "GET", "/api/wishlist")!.json as object[];
  const uuid = "00000000-0000-4000-8000-000000000199";
  const wish = {
    ...mine[0],
    uuid,
    title: "Middlemarch",
    work_key: "s0",
    work_id: "w-s0",
    store_editions: [{ source: "echo", product_id: "p-s0" }],
  };
  let removed = 0;
  await page.route("**/api/wishlist", (route) =>
    removed > 0
      ? route.fulfill({ status: 503, json: { error: "try again" } })
      : route.fulfill({ json: [...mine, wish] }),
  );
  await page.route(`**/api/wishlist/${uuid}`, (route) => {
    removed += 1;
    return route.fulfill({ json: { ...wish, status: "cancelled" } });
  });
  await page.goto(APP_ORIGIN + "/discover");
  const spotlight = page.getByRole("main");
  const failed = page.waitForResponse(
    (answered) => answered.url().endsWith("/api/wishlist") && answered.status() === 503,
  );
  await spotlight.getByRole("button", { name: "On your wishlist", exact: true }).click();
  await failed;
  await expect(spotlight.getByRole("button", { name: "Wishlist", exact: true })).toBeEnabled();
  expect(removed).toBe(1);
});

test("a wish made on a book's page shows on the page behind it", async ({ page }) => {
  await serveSamples(page, "owner");
  const mine = answer("owner", "GET", "/api/wishlist")!.json as object[];
  const wish = {
    ...mine[0],
    uuid: "00000000-0000-4000-8000-000000000199",
    title: "Middlemarch",
    work_key: "s0",
    work_id: "w-s0",
    store_editions: [{ source: "echo", product_id: "p-s0" }],
  };
  let wished = false;
  await page.route("**/api/wishlist", (route) => {
    if (route.request().method() === "POST") {
      expect(route.request().postDataJSON()).toMatchObject({
        title: "Middlemarch",
        store_editions: [{ source: "echo", product_id: "p-s0" }],
      });
      wished = true;
      return route.fulfill({ json: wish });
    }
    return route.fulfill({ json: wished ? [...mine, wish] : mine });
  });
  await page.route(`**/api/wishlist/${wish.uuid}`, (route) => {
    wished = false;
    return route.fulfill({ json: { ...wish, status: "cancelled" } });
  });
  await page.goto(APP_ORIGIN + "/discover");
  await page.getByRole("button", { name: "Open book" }).click();
  const main = page.getByRole("main", { name: "Middlemarch" });
  await main.getByRole("button", { name: "Wishlist", exact: true }).click();
  await expect(main.getByText("On your wishlist")).toBeVisible();
  await main.getByRole("button", { name: "Remove from wishlist" }).click();
  await expect(main.getByRole("button", { name: "Wishlist", exact: true })).toBeVisible();
  await main.getByRole("button", { name: "Wishlist", exact: true }).click();
  await expect(main.getByText("On your wishlist")).toBeVisible();
  await main.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page).toHaveURL(/\/discover$/);
  await expect(
    page.getByRole("region", { name: "Middlemarch" }).getByRole("button", { name: /ishlist/ }),
  ).toHaveAttribute("aria-pressed", "true");
});

test("a patron's stars, shelf and tags are saved from a book's page", async ({ page }) => {
  await serveSamples(page, "owner");
  let state: Record<string, unknown> = {
    is_finished: false,
    rating_overall: null,
    rating_performance: null,
    rating_story: null,
    tags: null,
  };
  const edits: object[] = [];
  const book = answer("owner", "GET", "/api/library/works/w-hound")!.json as object;
  await page.route("**/api/library/works/w-hound", (route) =>
    route.fulfill({ json: { ...book, state } }),
  );
  await page.route("**/api/library/works/w-hound/state", (route) => {
    const edit = route.request().postDataJSON() as Record<string, unknown>;
    edits.push(edit);
    state = { ...state, ...edit };
    return route.fulfill({ json: state });
  });
  await page.goto(APP_ORIGIN + "/books/w-hound");
  const main = page.getByRole("main", { name: /Baskervilles/ });
  await main.getByRole("button", { name: "Mark finished" }).click();
  await expect(main.getByRole("button", { name: "Finished", pressed: true })).toBeVisible();
  await main.getByRole("button", { name: "Add to shelf" }).click();
  await main.getByRole("button", { name: "Want to read" }).click();
  await expect(main.getByRole("button", { name: "On your shelf: Want to read" })).toBeVisible();
  await main.getByRole("textbox", { name: "Add a tag" }).fill("moor");
  await page.keyboard.press("Enter");
  await expect(main.getByRole("button", { name: "Remove moor" })).toBeVisible();
  await main.getByRole("button", { name: /^(Rate|Write|Edit)/ }).click();
  await main.getByRole("textbox", { name: "Your review", exact: true }).fill("Cold and bright.");
  await main.getByRole("button", { name: "Save", exact: true }).click();
  await expect(main.getByText("Cold and bright.")).toBeVisible();
  expect(edits.slice(0, 3)).toEqual([
    { is_finished: true },
    { reading_status: "want_to_read" },
    { tags: "moor" },
  ]);
  expect(edits[3]).toMatchObject({ review: { text: "Cold and bright.", title: null } });
});

test("the ratings can be narrowed to one site", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/books/w-hound");
  const ratings = page.getByRole("region", { name: "Ratings and reviews" });
  await expect(ratings.getByText("16,105 ratings · 934 reviews")).toBeVisible();
  await ratings.getByRole("button", { name: /^Libro\.fm/ }).click();
  await expect(ratings.getByText("214 ratings", { exact: true }).first()).toBeVisible();
  await expect(ratings.getByText("From Audible listeners")).toHaveCount(0);
  await expect(ratings.getByText(/shares its ratings here/)).toBeVisible();
  await ratings.getByRole("button", { name: /^Patrons/ }).click();
  await expect(ratings.getByText("Best heard after dark")).toBeVisible();
  await ratings.getByRole("button", { name: "Everyone" }).click();
  await expect(ratings.getByText("From Audible listeners")).toBeVisible();
});

test("the review form says when nobody else reads it", async ({ page }) => {
  await serveSamples(page, "owner");
  let sharing = false;
  await page.route("**/api/sharing/me", (route) => {
    sharing = (route.request().postDataJSON() as { reviews: boolean }).reviews;
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/works/w-hound/reviews?*", (route) =>
    route.fulfill({
      json: {
        enabled: true,
        sharing,
        reviews: [],
        total: 0,
        rating: {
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
    }),
  );
  await page.goto(APP_ORIGIN + "/books/w-hound");
  const ratings = page.getByRole("region", { name: "Ratings and reviews" });
  await ratings.getByRole("button", { name: /^(Rate|Write|Edit)/ }).click();
  await expect(ratings.getByText(/you chose not to share your reviews/)).toBeVisible();
  await expect(ratings.getByText("From patrons of this library")).toHaveCount(0);
  // The choice is the patron's to change right there.
  await ratings.getByRole("button", { name: "Share my reviews" }).click();
  await expect(ratings.getByText(/Patrons of this library can read/)).toBeVisible();
  await ratings.getByRole("button", { name: /share any of my reviews/ }).click();
  await expect(ratings.getByText(/you chose not to share your reviews/)).toBeVisible();
});

test("a book nobody knows, and one that did not load, say so", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/books/w-nobody");
  await expect(page.getByRole("heading", { name: "No such book" })).toBeVisible();
  let broken = true;
  await page.route("**/api/library/works/w-hound", (route) =>
    broken ? route.fulfill({ status: 500, json: { error: "boom" } }) : route.fallback(),
  );
  await page.goto(APP_ORIGIN + "/books/w-hound");
  await expect(page.getByRole("heading", { name: "Couldn't load this book" })).toBeVisible();
  broken = false;
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("heading", { name: /Baskervilles/, level: 1 })).toBeVisible();
});

test("a fill starts from Activity or a storage plugin's page, once confirmed", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "operator");
  const sent: unknown[] = [];
  let underWay = false;
  await page.route("**/api/library/fill", async (route) => {
    sent.push(route.request().postDataJSON());
    await route.fulfill({
      status: underWay ? 409 : 200,
      json: {
        ok: !underWay,
        message: "fill",
        job_id: "job-9",
        ...(underWay ? { error: "conflict" } : {}),
      },
    });
  });
  const questions: string[] = [];
  let agree = false;
  page.on("dialog", async (dialog) => {
    questions.push(dialog.message());
    await (agree ? dialog.accept() : dialog.dismiss());
  });

  // A bookstore has nothing to fill, and neither has the way to it.
  await page.goto(APP_ORIGIN + "/settings/plugins/libro");
  await expect(page.getByRole("switch", { name: "On", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy them" })).toHaveCount(0);

  // Neither has a drop folder, which no book is written to.
  const dropFolder = "**/api/config/plugin-instances/local-default/intake";
  await page.route(dropFolder, (route) =>
    route.fulfill({
      json: {
        plugin_instance_id: "local-default",
        revision: 1,
        intake: {
          settle_seconds: 60,
          scan_interval_seconds: 300,
          after_ingest: "move",
          attribute_to: "subfolder",
          ignore: [],
        },
      },
    }),
  );
  const role = page.waitForResponse(dropFolder);
  await page.goto(APP_ORIGIN + "/settings/plugins/local");
  await role;
  await expect(page.getByText("Changes made outside Bookclerk")).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy them" })).toHaveCount(0);
  await page.unroute(dropFolder);

  // One that is still starting can be filled once it runs, without a reload.
  let starting = true;
  await page.route("**/api/settings", async (route) => {
    const sample = answer("operator", "GET", "/api/settings")!.json as {
      plugins: { id: string; deployment?: { status: string } | null }[];
    };
    const plugins = sample.plugins.map((one) =>
      one.id === "local" && one.deployment && starting
        ? { ...one, deployment: { ...one.deployment, status: "materialized" } }
        : one,
    );
    await route.fulfill({ json: { ...sample, plugins } });
  });
  await page.goto(APP_ORIGIN + "/settings/plugins/local");
  const copy = page.getByRole("button", { name: "Copy them" });
  await expect(page.getByText("They can be copied here once it runs")).toBeVisible();
  await expect(copy).toBeDisabled();
  starting = false;
  await copy.click();
  await expect(copy).toBeEnabled();
  expect(questions).toHaveLength(1);
  expect(questions[0]).toContain("Nothing is downloaded from a store");
  expect(sent).toEqual([]);

  agree = true;
  await copy.click();
  await expect(
    page.getByText("Copying stored books to the destinations missing them."),
  ).toBeVisible();
  await page.getByRole("link", { name: "See it in Activity" }).click();
  await expect(page).toHaveURL(/\/activity$/);

  underWay = true;
  await page.getByRole("button", { name: "Fill destinations" }).click();
  await expect(page.getByText("Stored books are already being copied")).toBeAttached();
  expect(sent).toEqual([{}, {}]);
  expect(problems.filter((one) => !one.includes("409"))).toEqual([]);
});

test("a setting saved while a storage plugin starts is not undone by a late read", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  await serveSamples(page, "operator");
  let folder = "/srv/audiobooks";
  /** Resolves when its `open` is called. */
  const gate = () => {
    let open = () => {};
    const opened = new Promise<void>((resolve) => (open = resolve));
    return { open, opened };
  };
  const saving = gate();
  const saved = gate();
  const late = gate();
  let during = false;
  await page.route("**/api/settings", async (route) => {
    const sample = answer("operator", "GET", "/api/settings")!.json as {
      plugins: { id: string; deployment?: object | null; settings: object[] }[];
    };
    const plugins = sample.plugins.map((one) =>
      one.id === "local"
        ? {
            ...one,
            deployment: { ...one.deployment, status: "materialized" },
            settings: one.settings.map((option) => ({ ...option, value: folder })),
          }
        : one,
    );
    // The first read during the save answers last, with the old folder.
    if (during) {
      during = false;
      saving.open();
      await late.opened;
    }
    await route.fulfill({ json: { ...sample, plugins } });
  });
  await page.route("**/api/config/plugin-instances/local-default/config", async (route) => {
    if (route.request().method() === "PUT") {
      during = true;
      await saved.opened;
      folder = "/srv/books";
    }
    await route.fulfill({
      json: { plugin_instance_id: "local-default", revision: 1, settings: {}, secrets: {} },
    });
  });
  await page.goto(APP_ORIGIN + "/settings/plugins/local");
  await expect(page.getByText("They can be copied here once it runs")).toBeVisible();
  const row = page.locator("details").filter({ hasText: "Folder" });
  await row.locator("summary").click();
  await row.getByLabel("Folder", { exact: true }).fill("/srv/books");
  await row.getByRole("button", { name: "Save" }).click();
  await saving.opened;
  saved.open();
  await expect(row.locator("summary")).toContainText("/srv/books");
  const answered = page.waitForResponse("**/api/settings");
  late.open();
  await answered;
  await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(resolve)));
  await expect(row.locator("summary")).toContainText("/srv/books", { timeout: 1 });
});

test("Activity repeats a failed download, answers a delivery and opens what failed", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "owner");
  const sent: [string, unknown][] = [];
  // Both routes only queue work, so the sample answers cover neither.
  for (const url of ["**/api/library/acquire", "**/api/events/deliveries/*/acknowledge"]) {
    await page.route(url, async (route) => {
      sent.push([new URL(route.request().url()).pathname, route.request().postDataJSON()]);
      await route.fulfill({ json: { ok: true, message: "accepted", job_id: "job-9" } });
    });
  }
  await page.goto(APP_ORIGIN + "/library");
  await page
    .getByRole("link", {
      name: "Activity: 1 in progress, 1 scan under way, 1 to try again, 1 did not download, 1 delivery stopped",
    })
    .click();
  await expect(page).toHaveURL(/\/activity$/);
  await page.getByRole("button", { name: "Try again: The Time Machine did not download" }).click();
  await expect(page.getByText("Asked for again")).toBeAttached();
  await page.getByRole("button", { name: "Dismiss: delivery to discord" }).click();
  await expect(page.getByText("Dismiss: delivery to discord")).toBeAttached();
  expect(sent).toEqual([
    ["/api/library/acquire", { titles: ["B0SAMPLE04"], force: false, pdf_only: false }],
    [
      `/api/events/deliveries/${encodeURIComponent(`evt-discord:${folderKey("discord")}`)}/acknowledge`,
      {},
    ],
  ]);

  await expect(page.getByText("Cleared out old pictures", { exact: true })).toHaveCount(0);
  await page.getByRole("link", { name: "Show the library's own upkeep (1)" }).click();
  await expect(page.getByText("Cleared out old pictures", { exact: true })).toBeVisible();
  await expect(page).toHaveURL(/\?upkeep=1$/);

  await page.getByRole("link", { name: /^\d+ did not download$/ }).click();
  await expect(page).toHaveURL(/\/library\?status=error$/);
  await expect(page.locator("[data-work-id]")).toHaveCount(1);
  expect(problems).toEqual([]);
});

test("the Wishlist plays an arrived book, opens a book's page and adds a wish", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "owner");
  const queue = answer("owner", "GET", "/api/request-queue", null)!.json as {
    title: string;
    work_id: string;
  }[];
  const joined = queue.find((entry) => entry.title === "Great Expectations")!;
  const wished: unknown[] = [];
  await page.route("**/api/wishlist", async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const { title, queue_entry } = route.request().postDataJSON() as Record<string, unknown>;
    wished.push([title, queue_entry]);
    const sample = answer("owner", "GET", "/api/wishlist", null)!.json as object[];
    await route.fulfill({ status: 202, json: sample[0] });
  });
  await page.goto(APP_ORIGIN + "/wishlist");
  const ready = page.getByRole("region", { name: "Ready to play" });
  await expect(ready.getByRole("listitem")).toHaveCount(1);
  const mine = page.getByRole("region", { name: "Your wishlist" });
  await expect(mine.getByRole("listitem")).toHaveCount(5);
  await expect(mine.getByText("Downloading", { exact: true })).toBeVisible();

  await mine.getByRole("button", { name: "Open details for Jane Eyre" }).click();
  await expect(page).toHaveURL(/\/books\/.+\?from=wishlist$/);
  await expect(page.getByRole("heading", { name: "Jane Eyre", level: 1 })).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/\/wishlist$/);
  await expect(mine.getByRole("button", { name: "Open details for Jane Eyre" })).toBeFocused();

  const everyone = page.getByRole("region", { name: "Wished for by everyone" });
  await everyone.getByRole("button", { name: "Wishlist: add Great Expectations" }).click();
  // The wish names the row it joins.
  await expect.poll(() => wished).toEqual([["Great Expectations", { work_id: joined.work_id }]]);

  // Held, as in startPlaying: the samples have no audio.
  await page.route(/\/api\/playback\/sessions\/[^/]+\/stream\//, () => {});
  // With the wished recording gone since, no other is played in its place.
  const work = /\/api\/library\/works\/[^/]+$/;
  await page.route(work, (route) => {
    const { pathname } = new URL(route.request().url());
    const detail = answer("owner", "GET", pathname, null)!.json as { editions: object[] };
    const editions = detail.editions.map((edition) => ({ ...edition, id: "another" }));
    return route.fulfill({ json: { ...detail, editions } });
  });
  await ready.getByRole("button", { name: /^Play / }).click();
  await expect(page.getByRole("alert")).toContainText("is no longer on this server");
  await page.unroute(work);

  const streaming = page.waitForRequest(/\/stream\//);
  await ready.getByRole("button", { name: /^Play / }).click();
  await streaming;
  await expect(page.getByRole("region", { name: /player/i })).toBeVisible();
  expect(problems).toEqual([]);
});

test("the Wishlist asks again for a price whose store had not answered", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  await page.clock.install({ time: NOW_MS });
  const { problems } = await serveSamples(page, "owner");
  // The titles of each lookup the page sends.
  const asked: string[][] = [];
  await page.route("**/api/discover/purchase-hints/batch", async (route) => {
    const body = route.request().postDataJSON() as { queries: { title: string }[] };
    const sample = answer("owner", "POST", "/api/discover/purchase-hints/batch", body)!;
    const { results } = sample.json as { results: object[] };
    asked.push(body.queries.map((query) => query.title));
    const json = results.map((result, i) =>
      asked.length === 1 && body.queries[i].title === "Jane Eyre"
        ? { hints: [], best: null, incomplete: true }
        : result,
    );
    await route.fulfill({ json: { results: json } });
  });
  await page.goto(APP_ORIGIN + "/wishlist");
  const mine = page.getByRole("region", { name: "Your wishlist" });
  const jane = mine.getByRole("listitem").filter({ hasText: "Jane Eyre" });
  await expect(mine.getByText(/\$\d/).first()).toBeVisible();
  await expect(jane.getByText(/\$\d/)).toHaveCount(0);
  await page.clock.fastForward(2_001);
  await expect(jane.getByText(/\$\d/)).toBeVisible();
  await page.clock.fastForward(30_000);
  // Only the unfinished title is asked for again, and only until answered.
  expect(asked).toHaveLength(2);
  expect(new Set(asked[1])).toEqual(new Set(["Jane Eyre"]));
  expect(problems).toEqual([]);
});

test("My taste leaves a book out from under its part, and asks before a reset", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "owner");
  const sent: string[] = [];
  const taste = answer("owner", "GET", "/api/discover/taste", null)!.json as object;
  for (const url of ["**/api/discover/taste/exclusions/*", "**/api/discover/taste/choices"]) {
    await page.route(url, async (route) => {
      sent.push(`${route.request().method()} ${new URL(route.request().url()).pathname}`);
      await route.fulfill({ json: { ...taste, up_to_date: false } });
    });
  }
  await page.goto(APP_ORIGIN + "/taste");
  await page.getByText("The books behind it: Fantasy").click();
  await page.getByRole("button", { name: "Leave out Dracula" }).first().click();
  await expect(page.getByText("being worked out again with your changes")).toBeVisible();

  await page.getByRole("button", { name: "Reset my choices" }).click();
  await page.getByRole("button", { name: "Keep them" }).click();
  await page.getByRole("button", { name: "Reset my choices" }).click();
  expect(sent).toHaveLength(1);
  await page.getByRole("button", { name: "Forget my choices" }).click();
  await expect.poll(() => sent).toHaveLength(2);
  expect(sent[1]).toMatch(/\/taste\/choices$/);
  expect(problems).toEqual([]);
});

test("My taste shows the stores' closest books, and wishes for one from its page", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "owner");
  const wished: string[] = [];
  await page.route("**/api/wishlist", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    wished.push((route.request().postDataJSON() as { title: string }).title);
    return route.fulfill({ json: { uuid: "00000000-0000-4000-8000-000000000999" } });
  });
  await page.goto(APP_ORIGIN + "/taste");
  const shelf = page.getByRole("region", { name: "Closest to your taste at the stores" });
  await expect(shelf.getByText(/\d+% match with your taste$/)).toHaveText(
    ["94%", "90%", "86%", "82%", "78%", "74%", "70%"].map(
      (match) => `${match} match with your taste`,
    ),
  );

  const unwished = shelf.getByRole("listitem").filter({ hasNotText: "Wished for" });
  const title = (await unwished.first().getByRole("heading").textContent())!;
  await shelf.getByRole("button", { name: `Open details for ${title}` }).click();
  await expect(page).toHaveURL(/\/books\/.+\?from=taste$/);
  const book = page.getByRole("main", { name: title });
  await book.getByRole("button", { name: "Wishlist", exact: true }).click();
  await expect.poll(() => wished).toEqual([title]);
  await page.goBack();
  await expect(page).toHaveURL(/\/taste$/);
  await expect(shelf).toBeVisible();
  expect(problems).toEqual([]);
});

test("My taste shows the stores' books once the server has worked them out", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  await page.clock.install();
  const { problems } = await serveSamples(page, "owner");
  let reads = 0;
  const feed = answer("owner", "GET", "/api/discover/recommendations")!.json as {
    shelves: object[];
  };
  await page.route("**/api/discover/recommendations*", (route) => {
    reads += 1;
    if (reads === 1) return route.fulfill({ json: { state: "preparing", shelves: [] } });
    // The second answer is an older feed whose replacement is on its way.
    const older = { ...feed, state: "refreshing", shelves: feed.shelves.slice(0, 1) };
    return route.fulfill({ json: reads === 2 ? older : feed });
  });
  await page.goto(APP_ORIGIN + "/taste");
  const shelf = page.getByRole("region", { name: "Closest to your taste at the stores" });
  await expect.poll(() => reads).toBe(1);
  await expect(shelf).toHaveCount(0);
  await page.clock.runFor(16_000);
  await expect(shelf.getByRole("listitem").first()).toBeVisible();
  expect(await shelf.getByRole("listitem").count()).toBeLessThan(7);
  await page.clock.runFor(16_000);
  await expect(shelf.getByRole("listitem")).toHaveCount(7);
  const finished = reads;
  await page.clock.runFor(16_000);
  expect(reads, "a finished feed is not asked for again").toBe(finished);
  expect(problems).toEqual([]);
});

test("a passkey signs in with or without a username, and a pasted invitation opens here", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "signed-out");
  const begun: unknown[] = [];
  await page.route("**/api/auth/passkeys/login/begin", (route) => {
    begun.push(route.request().postDataJSON());
    return route.fulfill({
      json: { challenge_id: "c1", publicKey: { challenge: "AAAA", allowCredentials: [] } },
    });
  });
  // The reader closes the browser's passkey window each time.
  await page.addInitScript(() => {
    navigator.credentials.get = () => Promise.reject(new DOMException("", "NotAllowedError"));
  });
  // The daemon checks the ticket, then answers this address with the app.
  await page.route("**/invite?ticket=*", async (route) =>
    route.fulfill({ response: await route.fetch({ url: APP_ORIGIN + "/" }) }),
  );
  await page.goto(APP_ORIGIN + "/");
  await page.getByRole("button", { name: "Use a passkey" }).click();
  await expect(page.getByRole("alert")).toHaveText("Passkey sign-in was cancelled.");
  const hint = page.getByText("enter your username first, then use your passkey.");
  await expect(hint).toBeVisible();
  await page.getByLabel("Username").fill("robin");
  await expect(hint).toHaveCount(0);
  await page.getByRole("button", { name: "Use a passkey" }).click();
  await expect.poll(() => begun).toEqual([{}, { login: "robin" }]);
  await expect(hint).toHaveCount(0);

  await page.getByRole("button", { name: "I have an invitation" }).click();
  await page.getByLabel("Invitation link").fill("https://elsewhere.example/discover?ticket=a1");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("not an invitation link");
  await page.getByLabel("Invitation link").fill("https://elsewhere.example/invite?ticket=a1");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Accept your invitation" })).toBeVisible();
  expect(page.url()).toBe(APP_ORIGIN + "/invite?ticket=a1");
  expect(problems).toEqual([]);
});

test("Accounts sets an account's checks and connects a store with a password", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the same at every size; runs once");
  const { problems } = await serveSamples(page, "owner");
  const sent: [string, unknown][] = [];
  const answers: [string, object][] = [
    ["**/api/portal/sources/*/connections/*/scan", { enabled: false, title_count: 9 }],
    ["**/api/portal/sources/*/login", { ok: true }],
  ];
  for (const [url, json] of answers) {
    await page.route(url, async (route) => {
      sent.push([new URL(route.request().url()).pathname, route.request().postDataJSON()]);
      await route.fulfill({ json });
    });
  }
  await page.goto(APP_ORIGIN + "/accounts");
  const connected = page.getByRole("region", { name: "Connected" });
  const echo = connected.getByRole("listitem").filter({ hasText: "Echo Books" });
  await expect(echo).toContainText("9 books");
  const checks = echo.getByRole("checkbox", { name: "Check this account for new books" });
  await expect(checks).toBeChecked();
  await checks.click();
  await expect(checks).not.toBeChecked();
  // A signed-out account has nothing to check, and can still be revoked.
  const libro = connected.getByRole("listitem").filter({ hasText: "Libro.fm" });
  await expect(libro).toContainText("Signed out");
  await expect(libro.getByRole("checkbox")).toHaveCount(0);
  await expect(libro.getByRole("button", { name: /^Revoke/ }).first()).toBeEnabled();

  const add = page.getByRole("region", { name: "Add a bookstore" });
  await add.getByRole("button", { name: "Connect Echo Books" }).click();
  await add.getByLabel("Echo Books email").fill(" robin@example.com ");
  await add.getByLabel("Echo Books password").fill("sample");
  await add.getByRole("button", { name: "Save login" }).click();
  await expect(page.getByText(/^Echo Books is connected/)).toBeVisible();
  await expect(add.getByLabel("Echo Books password")).toHaveCount(0);
  expect(sent).toEqual([
    [
      `/api/portal/sources/${encodeURIComponent(folderKey("echo"))}/connections/robin%40echo/scan`,
      { enabled: false },
    ],
    ["/api/portal/sources/echo/login", { email: "robin@example.com", password: "sample" }],
  ]);
  expect(problems).toEqual([]);
});

/** Window sizes checked for the layout's edges, and the menu each one shows. */
const OTHER_SIZES = [
  { name: "very wide", width: 3440, height: 1440, tabBar: false },
  { name: "a phone on its side", width: 844, height: 390, tabBar: false },
  { name: "a small phone on its side", width: 667, height: 375, tabBar: false },
  { name: "a narrow phone", width: 320, height: 640, tabBar: true },
];

for (const size of OTHER_SIZES) {
  test(`pages use the whole window: ${size.name}`, async ({ page }, testInfo) => {
    test.skip(testInfo.project.name !== "desktop", "sets its own sizes; runs once");
    await page.setViewportSize({ width: size.width, height: size.height });
    const { problems } = await serveSamples(page, "owner");
    for (const path of [
      "/discover",
      "/library",
      "/wishlist",
      "/stats",
      "/accounts",
      "/library-status",
    ]) {
      await page.goto(APP_ORIGIN + path, { waitUntil: "networkidle" });
      const menu = page.getByRole("navigation", { name: "Main" });
      await expect(menu).toHaveCount(1);
      // The tab bar is the page's last thing; the other menu is in its first.
      const top = (await menu.boundingBox())!.y;
      expect(top > size.height / 2, `${path}: tab bar along the bottom`).toBe(size.tabBar);
      const main = (await page.locator("main").boundingBox())!;
      // Only the page's own padding, which never passes 1.25rem, is left.
      expect(main.x, `${path}: space at the left`).toBeLessThanOrEqual(25);
      expect(size.width - main.x - main.width, `${path}: space at the right`).toBeLessThanOrEqual(
        40,
      );
      const overflow = await page.evaluate(
        () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
      );
      expect(overflow, `${path}: scrolls sideways`).toBe(0);
    }
    expect(problems).toEqual([]);
  });
}

test("text and covers grow with a very wide window", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "sets its own sizes; runs once");
  await serveSamples(page, "owner");
  const measured: Record<number, { text: number; cover: number }> = {};
  for (const width of [1280, 1440, 3440, 5120]) {
    await page.setViewportSize({ width, height: 1000 });
    await page.goto(APP_ORIGIN + "/library", { waitUntil: "networkidle" });
    const cover = page.getByRole("region", { name: "Recently added" }).getByRole("listitem");
    measured[width] = {
      text: await page.evaluate(() => Number.parseFloat(getComputedStyle(document.body).fontSize)),
      cover: Math.round((await cover.first().boundingBox())!.width),
    };
  }
  expect(measured[1280]).toEqual({ text: 16, cover: 160 });
  expect(measured[1440]).toEqual({ text: 16, cover: 160 });
  expect(measured[3440]).toEqual({ text: 18.88, cover: 236 });
  // No further than that: a wider window has more of them instead.
  expect(measured[5120]).toEqual(measured[3440]);
});

test("Observability keeps each view in its address", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.goto(APP_ORIGIN + "/observability");
  const address = () => new URL(page.url()).search;
  await page.getByLabel("Show", { exact: true }).selectOption({ label: "Traces (spans)" });
  // A choice is only in the address once it runs.
  expect(address()).toBe("");
  await page.getByRole("button", { name: "Run", exact: true }).click();
  await expect.poll(address).toBe("?signal=spans");
  await page.getByRole("button", { name: "24 hours" }).click();
  await expect.poll(address).toBe("?range=24h&signal=spans");

  await page.getByTitle("Open this trace").first().click();
  await expect.poll(address).toBe(`?range=24h&trace=${SAMPLE_TRACE}`);
  await expect(page.getByRole("list", { name: "Spans" })).toBeVisible();
  // The arrow keys only move between the tabs; Enter opens one.
  await page.getByRole("tab", { name: "Trace" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "SQL" })).toBeFocused();
  await expect(page.getByRole("tabpanel", { name: "Trace" })).toBeVisible();
  await page.keyboard.press("Enter");
  await expect.poll(address).toBe("?view=sql&range=24h");
  await expect(page.getByRole("textbox", { name: "SQL" })).toHaveValue(/FROM spans/);

  await page.getByRole("textbox", { name: "SQL" }).fill("SELECT level FROM logs");
  await page.getByRole("button", { name: "Run SQL" }).click();
  await expect(page.getByRole("region", { name: "Your query's rows" })).toBeVisible();
  await page.goBack();
  await expect(page.getByRole("region", { name: "Your query's rows" })).toHaveCount(0);

  await page.goBack();
  await expect(page.getByRole("list", { name: "Spans" })).toBeVisible();
  await page.goBack();
  await expect(page.getByLabel("Show", { exact: true })).toHaveValue("spans");
  await expect(page.getByRole("button", { name: "24 hours" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  // Leaving the page leaves its address behind.
  await page.getByRole("link", { name: "Library", exact: true }).first().click();
  await expect.poll(address).toBe("");
});

test("a sample's player opens from both sides and leads to the book", async ({
  page,
}, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "the phone's player has no empty side");
  await serveSamples(page, "owner");
  await page.route("**/api/samples/**", (route) => route.fulfill({ status: 404, body: "" }));
  await page.route("**/api/library/editions/*/sample*", (route) =>
    route.fulfill({ status: 404, body: "" }),
  );
  await page.goto(APP_ORIGIN + "/discover");
  await page
    .getByRole("button", { name: /^Play a sample of / })
    .first()
    .click();
  const small = page.getByRole("region", { name: "Sample player" });
  await expect(small).toBeVisible();
  const full = page.getByRole("dialog");
  const play = small.getByRole("button", { name: /^Play$|^Pause$|try again/i });
  for (const side of ["left", "right"] as const) {
    const bar = (await small.boundingBox())!;
    const controls = (await play.boundingBox())!;
    const x = side === "left" ? controls.x - 90 : controls.x + controls.width + 90;
    await page.mouse.click(x, bar.y + bar.height - 20);
    await expect(full, side).toBeVisible();
    await expect(full.getByText("Sample", { exact: true })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(full).toHaveCount(0);
  }
  await small.getByRole("button", { name: "Book details" }).click();
  await expect(page).toHaveURL(/\/books\//);
  // From the full player over that page, it only closes.
  const address = page.url();
  await small.getByRole("button", { name: /^Open the player/ }).click();
  await full.getByRole("button", { name: "Book details" }).click();
  await expect(full).toHaveCount(0);
  await expect(page).toHaveURL(address);
});

test("covers load in the size they are drawn at", async ({ browser }, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "sets its own screen");
  for (const density of [1, 2]) {
    const context = await browser.newContext({
      viewport: { width: 1440, height: 1000 },
      deviceScaleFactor: density,
    });
    const page = await context.newPage();
    await serveSamples(page, "owner");
    // As the server lists a book with a picture; the samples' books have none.
    const stats = JSON.stringify(answer("owner", "GET", "/api/stats/taste")!.json);
    const pictured = stats.replace(
      /"cover_edition_id":"([^"]+)"/g,
      '$&,"cover_path":"/api/covers/$1"',
    );
    await page.route("**/api/stats/taste", (route) =>
      route.fulfill({ contentType: "application/json", body: pictured }),
    );
    for (const path of ["/stats", "/discover", "/series/ser-sherlock-holmes?from=library"]) {
      await page.goto(APP_ORIGIN + path, { waitUntil: "networkidle" });
      const covers = await page.evaluate((dpr) => {
        const sizes = [128, 240, 360, 540, 720, 1080];
        return [...document.querySelectorAll<HTMLImageElement>("main img")].flatMap((img) => {
          const asked = /^\/api\/covers\/.+\/(\w+)$/.exec(new URL(img.src).pathname)?.[1];
          // A blurred backdrop looks the same from a small picture.
          if (!asked || getComputedStyle(img).filter.includes("blur")) return [];
          const frame = img.parentElement!;
          const drawn = Math.max(frame.offsetWidth, frame.offsetHeight) * dpr;
          return [{ asked, drawn, fits: String(sizes.find((s) => s >= drawn) ?? "full") }];
        });
      }, density);
      expect(covers.length, path).toBeGreaterThan(0);
      expect(
        covers.filter((cover) => cover.asked !== cover.fits),
        `${path} at ${density}x`,
      ).toEqual([]);
    }
    await context.close();
  }
});

test("a cover that grows loads a larger picture and keeps it", async ({ page }) => {
  await serveSamples(page, "owner");
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(APP_ORIGIN + "/series/ser-sherlock-holmes?from=library");
  const cover = firstSimilarCover(page);
  await cover.scrollIntoViewIfNeeded();
  await expect(cover).toHaveAttribute("src", /\/240$/);
  const frame = cover.locator("..");
  await frame.evaluate((el) => (el.style.height = "300px"));
  await expect(cover).toHaveAttribute("src", /\/360$/);
  await expect(cover).toBeVisible();
  await frame.evaluate((el) => (el.style.height = "60px"));
  await page.evaluate(
    () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))),
  );
  await expect(cover).toHaveAttribute("src", /\/360$/);
});

/**
 * Answers every cover with a picture whose longer side is the size asked for.
 *
 * @param page - The page.
 * @param ratio - Width over height.
 * @param fails - Whether to refuse a size.
 * @returns The sizes asked for, in order.
 */
async function serveCovers(
  page: Page,
  ratio: number,
  fails: (size: number) => boolean = () => false,
): Promise<number[]> {
  const asked: number[] = [];
  await page.route(/\/api\/covers\/.+\/\d+$/, (route) => {
    const size = Number(route.request().url().split("/").at(-1));
    asked.push(size);
    if (fails(size)) return route.fulfill({ status: 503, body: "" });
    const [width, height] = ratio < 1 ? [size * ratio, size] : [size, size / ratio];
    return route.fulfill({
      contentType: "image/svg+xml",
      body: `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"/>`,
    });
  });
  return asked;
}

/**
 * The first cover under "Similar series". It is not the first picture there:
 * a placeholder stands in front of each cover until that has loaded, then
 * leaves the page.
 *
 * @param page - The page.
 * @returns The cover's own picture.
 */
function firstSimilarCover(page: Page): Locator {
  return page
    .getByRole("region", { name: "Similar series" })
    .locator('img[src*="/api/covers/"]')
    .first();
}

test("a cropped portrait loads the size that fills its frame", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "sizes for a screen of density 1");
  await serveSamples(page, "owner");
  await serveCovers(page, 0.5);
  await page.setViewportSize({ width: 1440, height: 1000 });
  await page.goto(APP_ORIGIN + "/series/ser-sherlock-holmes?from=library");
  const cover = firstSimilarCover(page);
  await cover.scrollIntoViewIfNeeded();
  const enough = () =>
    cover.evaluate((img: HTMLImageElement) => img.naturalWidth >= img.offsetWidth);
  await expect.poll(enough).toBe(true);
  await expect(cover).toHaveAttribute("src", /\/(360|540)$/);
});

test("a cover stays while its larger picture fails, then takes it", async ({ page }) => {
  await page.clock.install();
  await serveSamples(page, "owner");
  let down = true;
  const asked = await serveCovers(page, 1, (size) => down && size === 1080);
  await page.goto(APP_ORIGIN + "/series/ser-sherlock-holmes?from=library");
  const cover = firstSimilarCover(page);
  await cover.scrollIntoViewIfNeeded();
  const loaded = () =>
    cover.evaluate((img: HTMLImageElement) => (img.complete ? img.naturalWidth : 0));
  await expect.poll(loaded).toBeGreaterThan(0);
  const before = await cover.getAttribute("src");
  const edge = await page.evaluate(() => 1000 / window.devicePixelRatio);
  await cover.locator("..").evaluate((el, px) => (el.style.height = `${px}px`), edge);
  await expect.poll(() => asked.includes(1080)).toBe(true);
  await expect(cover).toHaveAttribute("src", before!);
  expect(await loaded()).toBeGreaterThan(0);
  down = false;
  await page.clock.fastForward(10_000);
  await expect(cover).toHaveAttribute("src", /\/1080$/);
  await expect.poll(loaded).toBe(1080);
});

test("the cards of a row are as tall as each other", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name !== "desktop", "a phone has one card across");
  await page.setViewportSize({ width: 1600, height: 900 });
  await serveSamples(page, "owner");
  const heights = (list: Locator) =>
    list.evaluate((el) => {
      const cards = [...el.children].map((card) => card.getBoundingClientRect());
      const top = cards[0]?.top;
      return cards.filter((card) => card.top === top).map((card) => Math.round(card.height));
    });
  for (const [path, name] of [
    ["/accounts", "Echo Books"],
    ["/library-status", "Kit's laptop"],
  ] as const) {
    await page.goto(APP_ORIGIN + path, { waitUntil: "networkidle" });
    const list = page.locator("main ul").filter({ hasText: name }).first();
    const row = await heights(list);
    expect(row.length, path).toBeGreaterThan(1);
    expect(new Set(row).size, `${path}: ${row.join(", ")}`).toBe(1);
  }
  for (const [path, name] of [
    ["/series/ser-sherlock-holmes?from=library", "Similar series"],
    ["/authors/ctb-arthur-conan-doyle?from=library", "Similar authors"],
  ] as const) {
    for (const width of [1600, 3440]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.goto(APP_ORIGIN + path, { waitUntil: "networkidle" });
      const cards = page.getByRole("region", { name }).getByRole("link");
      const row = await cards.evaluateAll((all) =>
        all.map((a) => Math.round(a.getBoundingClientRect().height)),
      );
      expect(row.length, path).toBeGreaterThan(1);
      expect(new Set(row).size, `${path} at ${width}: ${row.join(", ")}`).toBe(1);
    }
  }
});
