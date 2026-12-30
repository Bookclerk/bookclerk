import { lazy, Suspense, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AppTabBar } from "@/components/AppNav";
import { LoginPage } from "@/components/LoginPage";
import { NotFoundPage } from "@/components/NotFoundPage";
import { PlayerBar } from "@/components/PlayerBar";
import { PreferencesProvider } from "@/components/PreferencesDialog";
import { useTheme } from "@/components/useTheme";
import { Button } from "@/components/ui/button";
import {
  authMe,
  authMeUntilAnswered,
  endElevate,
  fetchPreferences,
  leaveIdentity,
  signOut,
  stopImpersonate,
  type AppView,
  type AuthRole,
  type AuthSession,
} from "@/lib/api";
import { arrivalReturn, watchArrival } from "@/lib/arrival";
import { impersonationOverNotice, oneTabAtATime, watchImpersonation } from "@/lib/impersonation";
import {
  dismissWelcome,
  fetchJoinStatus,
  rememberApproveReturn,
  takeApproveReturn,
  welcomeDismissed,
} from "@/lib/join";
import { viewerOf } from "@/lib/viewer";
import {
  bookFromPath,
  pathForBook,
  searchWithFormat,
  type BookRoute,
  type BookSeed,
} from "@/lib/bookRoute";
import { BookNavContext } from "@/lib/bookNav";
import { discoverSearchFromMeta } from "@/lib/catalogTitle";
import { writeLibraryAddress } from "@/lib/libraryAddress";
import { useLiveLibraryTheme } from "@/lib/libraryTheme";
import { metaSearchQuery } from "@/lib/libraryWorks";
import {
  bookHomeView,
  dropTicketUnlessInvitePath,
  entityFromPath,
  entityHomeView,
  isAppPath,
  isInvitePath,
  isCancelRecoveryPath,
  isResetPasswordPath,
  isVerifyEmailPath,
  joinPage,
  keepsAddressAcrossSignIn,
  normalizeAppView,
  pathForEntity,
  pathForView,
  queueDiscoverSearch,
  resolveView,
  syncUrlToView,
  viewFromPath,
  type EntityRoute,
} from "@/lib/routes";
import { readStepUpProblem } from "@/lib/stepUp";
import { EntityNavContext } from "@/lib/entityNav";
import { canListenAs } from "@/lib/desktop";
import {
  SERVER_CAN_ALL,
  ServerCanContext,
  onServerChange,
  serverCanOf,
  withServerCan,
} from "@/lib/serverCan";
import { showActivityNav, showObservabilityNav, showStatusNav } from "@/lib/nav";
import { announceReturn, announceSessionChange, onSessionChange } from "@/lib/sessionSync";
import { setPricesVisible } from "@/lib/pricesVisible";
import { warmPageImages } from "@/lib/pageImageWarm";
import type { MetaSearch } from "@/components/useNameLinks";
import { settingsFromPath, type SettingsPageId, type SettingsRoute } from "@/lib/settingsPages";

const ActivityPage = lazy(() =>
  import("@/components/ActivityPage").then((m) => ({ default: m.ActivityPage })),
);
const AccountsPage = lazy(() =>
  import("@/components/AccountsPage").then((m) => ({ default: m.AccountsPage })),
);
const BookPage = lazy(() => import("@/components/BookPage").then((m) => ({ default: m.BookPage })));
const DiscoverPage = lazy(() =>
  import("@/components/DiscoverPage").then((m) => ({ default: m.DiscoverPage })),
);
const EntityPage = lazy(() =>
  import("@/components/EntityPage").then((m) => ({ default: m.EntityPage })),
);
const LibraryPage = lazy(() =>
  import("@/components/LibraryPage").then((m) => ({ default: m.LibraryPage })),
);
const MfaEnrollDialog = lazy(() =>
  import("@/components/MfaEnrollDialog").then((m) => ({
    default: m.MfaEnrollDialog,
  })),
);
const SettingsPage = lazy(() =>
  import("@/components/SettingsPage").then((m) => ({ default: m.SettingsPage })),
);
const StatusPage = lazy(() =>
  import("@/components/StatusPage").then((m) => ({ default: m.StatusPage })),
);
const ObservabilityPage = lazy(() =>
  import("@/components/ObservabilityPage").then((m) => ({ default: m.ObservabilityPage })),
);
const StatsPage = lazy(() =>
  import("@/components/StatsPage").then((m) => ({ default: m.StatsPage })),
);
const TastePage = lazy(() =>
  import("@/components/TastePage").then((m) => ({ default: m.TastePage })),
);
const WishlistPage = lazy(() =>
  import("@/components/WishlistPage").then((m) => ({ default: m.WishlistPage })),
);
const JoinApprovePage = lazy(() =>
  import("@/components/JoinApprovePage").then((m) => ({ default: m.JoinApprovePage })),
);
const ConnectAccountPage = lazy(() =>
  import("@/components/ConnectAccountPage").then((m) => ({ default: m.ConnectAccountPage })),
);
const PlayerApprovePage = lazy(() =>
  import("@/components/PlayerApprovePage").then((m) => ({ default: m.PlayerApprovePage })),
);
const VerifyEmailPage = lazy(() =>
  import("@/components/VerifyEmailPage").then((m) => ({ default: m.VerifyEmailPage })),
);
const ResetPasswordPage = lazy(() =>
  import("@/components/ResetPasswordPage").then((m) => ({ default: m.ResetPasswordPage })),
);
const CancelRecoveryPage = lazy(() =>
  import("@/components/CancelRecoveryPage").then((m) => ({ default: m.CancelRecoveryPage })),
);
const ClerkApprovePage = lazy(() =>
  import("@/components/ClerkApprovePage").then((m) => ({ default: m.ClerkApprovePage })),
);
const JoinCallbackPage = lazy(() =>
  import("@/components/JoinCallbackPage").then((m) => ({ default: m.JoinCallbackPage })),
);
const LinkCallbackPage = lazy(() =>
  import("@/components/LinkCallbackPage").then((m) => ({ default: m.LinkCallbackPage })),
);
const ClerkCallbackPage = lazy(() =>
  import("@/components/ClerkCallbackPage").then((m) => ({ default: m.ClerkCallbackPage })),
);
const WelcomeScreen = lazy(() =>
  import("@/components/WelcomeScreen").then((m) => ({ default: m.WelcomeScreen })),
);

/**
 * Before the session check: an SSO sign-in started on the consent page
 * comes back to `/`; send it back to the consent page.
 */
function restoreApproveReturn(): void {
  if (window.location.pathname !== "/") return;
  const back = takeApproveReturn() ?? arrivalReturn(new URL(window.location.href));
  if (back) window.history.replaceState(null, "", back);
}

/** What a book's history entry keeps: how the page it was opened from listed it. */
interface BookEntry {
  /** The title as listed. */
  bookSeed?: BookSeed | null;
  /** Who it was listed for; see {@link OpenedBook.seenBy}. */
  seenBy?: string | null;
  /** The page it was opened over; see {@link OpenedBook.over}. */
  over?: string | null;
}

/** A book's page as the address names it. */
interface OpenedBook {
  /** Which book. */
  route: BookRoute;
  /** What the page it was opened from knew of it. */
  seed: BookSeed | null;
  /**
   * Who `seed` was listed for. It can hold a patron's own notes and wish, and
   * the browser keeps it past a sign-out, so nobody else is shown it.
   */
  seenBy: string | null;
  /**
   * The path and query of the page it was opened over, passed on to a book
   * opened from this one; null when the app was opened at the book.
   */
  over: string | null;
}

/** The book the current address is the page of, or null on any other page. */
function bookAtAddress(): OpenedBook | null {
  const route = bookFromPath(window.location.pathname);
  if (!route) return null;
  const entry = window.history.state as BookEntry | null;
  return {
    route,
    seed: entry?.bookSeed ?? null,
    seenBy: entry?.seenBy ?? null,
    over: entry?.over ?? null,
  };
}

type AuthState = "loading" | "anon" | "authed";

/**
 * Full-viewport placeholder while a lazy route chunk loads.
 */
function AppLoading() {
  return (
    <div className="flex min-h-full items-center justify-center text-sm text-ink/70">
      Loading Bookclerk…
    </div>
  );
}

function PageSuspense({ children }: { children: ReactNode }) {
  return <Suspense fallback={<AppLoading />}>{children}</Suspense>;
}

/** The Settings page the address names; the bare `/settings` for any other. */
function openedSettings(): SettingsRoute {
  return settingsFromPath(window.location.pathname) ?? { page: null };
}

/**
 * True when host policy requires a passkey or TOTP and this user has neither.
 */
function needsSecondFactorEnrollment(session: AuthSession | null): boolean {
  return Boolean(
    session?.user && session.second_factor?.required && !session.second_factor.enrolled,
  );
}

function formatAuthRole(role?: AuthRole | string): string {
  switch (role) {
    case "owner":
      return "Owner";
    case "administrator":
      return "Administrator";
    case "member":
      return "Member";
    case "operator":
      return "Operator";
    default:
      return role?.trim() || "";
  }
}

/**
 * Root SPA shell — auth gate, URL sync, and view routing.
 */
export default function App() {
  const [auth, setAuth] = useState<AuthState>("loading");
  const [session, setSession] = useState<AuthSession | null>(null);
  useLiveLibraryTheme(session !== null);
  const { setPreference: setThemePreference } = useTheme();
  // Store links the app builds itself follow the patron's member controls.
  useEffect(() => {
    setPricesVisible(session?.see_prices ?? true);
  }, [session]);
  // One value while the session stands, so its readers are not all drawn again.
  const serverCan = useMemo(() => (session ? serverCanOf(session) : SERVER_CAN_ALL), [session]);
  // Asked again when a setting changed, and once after a sign-in, whose
  // answer does not say.
  const serverCanUnknown = session !== null && session.acquires_books === undefined;
  useEffect(() => {
    if (auth !== "authed") return;
    let latest = 0;
    const ask = () => {
      const asked = ++latest;
      void authMe()
        .then((me) => {
          if (asked === latest) setSession((s) => (s ? withServerCan(s, me) : s));
        })
        .catch(() => {
          /* the next request notices */
        });
    };
    if (serverCanUnknown) ask();
    const stop = onServerChange(ask);
    return () => {
      latest = -1;
      stop();
    };
  }, [auth, serverCanUnknown]);
  // Join a library pages own their URL until they hand over to the app.
  const [join, setJoin] = useState(() => {
    restoreApproveReturn();
    return joinPage(window.location.pathname);
  });
  const [welcome, setWelcome] = useState<{ defaultBranchName: string } | null>(null);
  // Which Settings page, from the address.
  const [settingsRoute, setSettingsRoute] = useState<SettingsRoute>(() => openedSettings());
  // Why an operator sign-in through a provider was refused. Read before the
  // address drops the reason; the message goes once Settings has been left.
  const [stepUpProblem, setStepUpProblem] = useState(() =>
    readStepUpProblem(window.location.search),
  );
  // A series or person page, shown inside the view it was
  // opened from.
  const [entity, setEntity] = useState<EntityRoute | null>(() =>
    entityFromPath(window.location.pathname),
  );
  // A book's page, shown over the page it was opened from.
  const [book, setBook] = useState<OpenedBook | null>(bookAtAddress);
  // Whether a page is loaded behind the book: not when the app was opened
  // at the book's own address.
  const [behindBook, setBehindBook] = useState(() => book === null);
  // The page a book was just left for, as that book's entry names it: going
  // forward to the book finds the same page behind it.
  const returnedTo = useRef<string | null>(null);
  // Bumped to load the current view's page anew.
  const [pageRun, setPageRun] = useState(0);
  const [view, setView] = useState<AppView>(() =>
    book
      ? bookHomeView()
      : entityFromPath(window.location.pathname)
        ? entityHomeView()
        : (viewFromPath(window.location.pathname) ?? "discover"),
  );
  // What was pressed to open the book, focused again on the way back.
  const opener = useRef<HTMLElement | null>(null);
  // Counts the session checks asked for after the first, on page load.
  const [sessionCheck, setSessionCheck] = useState(0);
  // Why the sign-in page is showing, when nobody pressed Sign out.
  const [signInNotice, setSignInNotice] = useState<string | null>(null);
  const knownPath =
    isAppPath(window.location.pathname) || bookFromPath(window.location.pathname) !== null;
  // A mailed verification or password-reset link owns its page whether or
  // not anyone is signed in; it leaves through a full load of the app.
  const [verifyEmailPage] = useState(() => isVerifyEmailPath());
  const [resetPasswordPage] = useState(() => isResetPasswordPath());
  const [cancelRecoveryPage] = useState(() => isCancelRecoveryPath());

  useEffect(() => {
    if (!knownPath || verifyEmailPage || resetPasswordPage || cancelRecoveryPage) return;
    dropTicketUnlessInvitePath();
    let cancelled = false;
    void (async () => {
      try {
        const me = await authMeUntilAnswered(() => cancelled);
        if (cancelled || me === null) return;
        announceReturn();
        if (me.authenticated) setSignInNotice(null);
        if (me.authenticated && joinPage() != null) {
          if (keepsAddressAcrossSignIn(joinPage())) takeApproveReturn();
          setSession(me);
          setAuth("authed");
        } else if (me.authenticated && bookFromPath(window.location.pathname)) {
          // So does a book's page.
          setSession(me);
          setEntity(null);
          setBook(bookAtAddress());
          setView(bookHomeView());
          setAuth("authed");
        } else if (me.authenticated && entityFromPath(window.location.pathname)) {
          // An entity page keeps its address; its view is where it came from.
          setSession(me);
          setBook(null);
          setEntity(entityFromPath(window.location.pathname));
          setView(entityHomeView());
          setAuth("authed");
        } else if (me.authenticated) {
          const fromInvite = isInvitePath();
          const next = resolveView(fromInvite ? "/" : window.location.pathname, me.default_view);
          // Not an entity path: drop a page kept from before signing out.
          setEntity(null);
          setBook(null);
          setSession(me);
          setView(next);
          if (fromInvite) {
            window.history.replaceState(null, "", "/");
          } else {
            syncUrlToView(next, "replace");
          }
          setAuth("authed");
        } else {
          setAuth("anon");
        }
      } catch {
        if (!cancelled) setAuth("anon");
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [knownPath, verifyEmailPage, resetPasswordPage, cancelRecoveryPage, sessionCheck]);

  // Another tab signed out, signed in or switched who it acts as: this
  // tab's pages belong to someone who is no longer signed in, so they are
  // taken down at once (with whatever they still had in flight) and the
  // library is asked again who this is. An elevation keeps the person, so
  // the pages stay and only the session is read again. A check still
  // running may have read the session from before the change, so it is
  // started over.
  useEffect(() => {
    if (auth === "anon") return;
    let cancelled = false;
    // Only the check for the latest change counts: an older one may answer
    // after it, with the session from before.
    let latest = 0;
    const stop = onSessionChange((change) => {
      const asked = ++latest;
      if (change === "elevation") {
        if (auth === "loading") {
          setSessionCheck((n) => n + 1);
          return;
        }
        const stale = () => cancelled || asked !== latest;
        void authMeUntilAnswered(stale)
          .then((me) => {
            if (me === null || stale()) return;
            setSession(me.authenticated ? me : null);
            if (me.authenticated) return;
            // Ending an elevation can leave nobody signed in: what this tab
            // was playing or had looked up ends too.
            setAuth("anon");
            void leaveIdentity();
          })
          .catch(() => {
            /* the next request notices */
          });
        return;
      }
      setSignInNotice(null);
      setSession(null);
      setWelcome(null);
      setAuth("loading");
      void leaveIdentity().then(() => setSessionCheck((n) => n + 1));
    });
    return () => {
      cancelled = true;
      stop();
    };
  }, [auth]);

  // Impersonation ends with the operator session behind it. Just before, its
  // pages, which belong to the other person, are taken down and both are
  // stopped, so an Owner is signed in as themselves again. When it is too
  // late for that (the computer slept), the sign-in page says why.
  const impersonating = session?.impersonating;
  const impersonationOver = useRef<() => boolean>(() => false);
  useEffect(() => {
    if (!impersonating) return;
    const watch = watchImpersonation(impersonating.expires_in_secs, () => {
      setSignInNotice(impersonationOverNotice(impersonating));
      setSession(null);
      setWelcome(null);
      setAuth("loading");
      void oneTabAtATime(() => stopImpersonate().then(endElevate))
        .catch(() => {
          /* the session check below shows who is signed in */
        })
        .then(() => setSessionCheck((n) => n + 1));
    });
    impersonationOver.current = watch.over;
    return () => {
      watch.stop();
      impersonationOver.current = () => false;
    };
  }, [impersonating]);

  // Whose eyes the pages are read for, as the keys below say it.
  const viewer = session ? viewerOf(session) : null;
  // Whether books show their taste match, and whose choice that is: starting or
  // ending an impersonation reads the preferences of the person now viewed.
  const [tasteMatchRead, setTasteMatchRead] = useState<{ viewer: string; shown: boolean } | null>(
    null,
  );
  const storedTasteMatch = tasteMatchRead?.viewer === viewer ? tasteMatchRead.shown : null;
  useEffect(() => {
    if (auth !== "authed" || viewer === null) return;
    let cancelled = false;
    void fetchPreferences()
      .then((prefs) => {
        if (cancelled) return;
        setThemePreference(prefs.theme);
        setTasteMatchRead({ viewer, shown: prefs.show_taste_match });
      })
      .catch(() => {
        // Keep the local theme, and show the match as it starts out.
        if (!cancelled) setTasteMatchRead({ viewer, shown: true });
      });
    return () => {
      cancelled = true;
    };
  }, [auth, viewer, setThemePreference]);

  useEffect(() => {
    if (!knownPath || auth !== "authed") return;
    const onPopState = () => {
      const opened = bookAtAddress();
      setBook(opened);
      if (opened) {
        const home = bookHomeView();
        // Only from another book over the same page, or from the page the
        // book was just left for, is the page behind it known to be the one
        // this book was opened from. Any other is let go, and Back loads the
        // right one from its own address.
        const same = book || (opened.over !== null && opened.over === returnedTo.current);
        if (!same || home !== view) setBehindBook(false);
        else if (!book && document.activeElement instanceof HTMLElement) {
          opener.current = document.activeElement;
        }
        setView(home);
        return;
      }
      setBehindBook(true);
      const address = `${window.location.pathname}${window.location.search}`;
      returnedTo.current = book?.over === address ? address : null;
      const page = entityFromPath(window.location.pathname);
      setEntity(page);
      if (page) {
        setView(entityHomeView());
        return;
      }
      const pathView = viewFromPath(window.location.pathname);
      if (pathView) {
        setSettingsRoute(openedSettings());
        setView(pathView);
        return;
      }
      // `/` or other app root → fall back to the signed-in default.
      const fallback = normalizeAppView(session?.default_view);
      setView(fallback);
      syncUrlToView(fallback, "replace");
    };
    window.addEventListener("popstate", onPopState);
    return () => window.removeEventListener("popstate", onPopState);
  }, [knownPath, auth, session?.default_view, book, view]);

  function navigate(next: AppView, settings: SettingsRoute = { page: null }) {
    setSettingsRoute(settings);
    setStepUpProblem(null);
    setEntity(null);
    if (book) {
      // The page behind the book may show an older address than this one.
      setBook(null);
      setBehindBook(true);
      setPageRun((n) => n + 1);
    }
    setView(next);
    syncUrlToView(next, "push", settings);
  }

  /** Opens a book's page over the current one, which stays loaded behind it. */
  function openBook(route: BookRoute, seed?: BookSeed) {
    if (!book && document.activeElement instanceof HTMLElement) {
      opener.current = document.activeElement;
    }
    const from = view === "discover" ? "" : `?from=${view}`;
    const over = book ? book.over : `${window.location.pathname}${window.location.search}`;
    const entry: BookEntry = { bookSeed: seed ?? null, seenBy: viewer, over };
    const search = searchWithFormat(from, seed?.format);
    window.history.pushState(entry, "", `${pathForBook(route)}${search}`);
    setBook({ route, seed: seed ?? null, seenBy: viewer, over });
  }

  /** Back to the page the book was opened from, or to its view on a direct visit. */
  function leaveBook() {
    const entry = window.history.state as BookEntry | null;
    // Only an entry the app made has one of its pages before it.
    if (entry && "bookSeed" in entry) window.history.back();
    else navigate(view);
  }

  /** Searches for a name or genre from a book's page, where the book was opened from. */
  const searchFromBook: MetaSearch = (kind, value, conceptId) => {
    if (view !== "library") {
      queueDiscoverSearch(discoverSearchFromMeta(kind, value));
      navigate("discover");
      return;
    }
    // Genres are not in the search index: filter by the genre. The filter's
    // values are concept ids; a raw label still filters.
    const search = writeLibraryAddress("", {
      format: null,
      browse: "titles",
      q: kind === "genres" ? "" : metaSearchQuery(kind, value),
      filters: kind === "genres" ? { genre: [conceptId ?? value] } : {},
      place: "all",
      sort: "title",
      everything: false,
    });
    window.history.pushState(null, "", `${pathForView("library")}${search}`);
    navigate("library");
  };

  /** Opens a series or person page inside the current view. */
  function openEntity(route: EntityRoute) {
    const from = view === "library" ? "?from=library" : "";
    window.history.pushState(null, "", `${pathForEntity(route)}${from}`);
    setBook(null);
    setBehindBook(true);
    setView(view === "library" ? "library" : "discover");
    setEntity(route);
  }

  const bookOpen = book !== null;
  useEffect(() => {
    if (bookOpen) return;
    // The button only takes the focus while its page is still there.
    if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
    opener.current = null;
  }, [bookOpen]);

  // A fresh install's operator first chooses: start a new library, or join
  // one (the welcome screen).
  useEffect(() => {
    if (auth !== "authed" || join != null) return;
    if (session?.role !== "operator" || session.impersonating || welcomeDismissed()) return;
    let cancelled = false;
    void fetchJoinStatus()
      .then((status) => {
        if (!cancelled && status.fresh) {
          setWelcome({ defaultBranchName: status.default_branch_name });
        }
      })
      .catch(() => {
        /* no welcome screen: the app works as before */
      });
    return () => {
      cancelled = true;
    };
  }, [auth, join, session?.role, session?.impersonating]);

  // Once signed in, load the Library, Wishlist and Accounts images into the
  // browser's cache behind the first page, so those pages open with their
  // thumbnails (see pageImageWarm.ts). Again for each person acted as.
  const warmIdentity = session ? `${session.role}:${session.user?.id ?? ""}` : null;
  useEffect(() => {
    if (auth !== "authed" || join != null || warmIdentity === null) return;
    let cancelled = false;
    void warmPageImages(() => cancelled);
    return () => {
      cancelled = true;
    };
  }, [auth, join, warmIdentity]);

  // A page opened from one of the library's messages is reported once the
  // person it was sent to is signed in and uses it.
  const visitorId = session?.impersonating ? null : (session?.user?.id ?? null);
  useEffect(() => {
    if (auth !== "authed" || join != null || visitorId === null) return;
    return watchArrival();
  }, [auth, join, visitorId]);

  // Signing in on the consent page (or a patron link's callback) with SSO
  // leaves the SPA and comes back to `/`: remember where to return.
  useEffect(() => {
    if (auth === "anon" && keepsAddressAcrossSignIn(join)) {
      rememberApproveReturn(
        `${window.location.pathname}${window.location.search}${window.location.hash}`,
      );
    }
  }, [auth, join]);

  /** Leaves a Join page or the welcome screen for a Settings page. */
  function openSettings(page: SettingsPageId) {
    setJoin(null);
    setWelcome(null);
    navigate("settings", { page });
  }

  function onLoginSuccess(next: AuthSession) {
    // A tab still showing someone else now has this session's cookie.
    announceSessionChange("identity");
    setSignInNotice(null);
    if (joinPage() != null) {
      if (keepsAddressAcrossSignIn(joinPage())) takeApproveReturn();
      setSession(next);
      setAuth("authed");
      return;
    }
    if (bookFromPath(window.location.pathname)) {
      setSession(next);
      setEntity(null);
      setBook(bookAtAddress());
      setView(bookHomeView());
      setAuth("authed");
      return;
    }
    if (entityFromPath(window.location.pathname)) {
      setSession(next);
      setBook(null);
      setEntity(entityFromPath(window.location.pathname));
      setView(entityHomeView());
      setAuth("authed");
      return;
    }
    const fromInvite = isInvitePath();
    const resolved = resolveView(fromInvite ? "/" : window.location.pathname, next.default_view);
    // Not an entity path: drop a page kept from before signing out.
    setEntity(null);
    setBook(null);
    setSession(next);
    setView(resolved);
    if (fromInvite) {
      window.history.replaceState(null, "", "/");
    } else {
      syncUrlToView(resolved, "replace");
    }
    setAuth("authed");
  }

  function onLogout() {
    // Pages also call this when a request finds nobody signed in.
    const over = impersonating && impersonationOver.current();
    setSignInNotice(over ? impersonationOverNotice(impersonating) : null);
    if (over) void leaveIdentity();
    setSession(null);
    setAuth("anon");
  }

  async function onStopImpersonate() {
    try {
      await stopImpersonate();
      const me = await authMe();
      setSession(me);
    } catch {
      /* keep banner; next navigation will refresh */
    }
  }

  async function onEndElevation() {
    try {
      await endElevate();
      const me = await authMe();
      setSession(me);
    } catch {
      /* keep banner; next navigation will refresh */
    }
  }

  async function refreshSession() {
    const me = await authMe();
    setSession(me);
  }

  // Unknown paths stay a branded 404 (API/static assets are not SPA routes).
  if (!knownPath) {
    return <NotFoundPage />;
  }

  if (verifyEmailPage) {
    return (
      <PageSuspense>
        <VerifyEmailPage />
      </PageSuspense>
    );
  }

  if (resetPasswordPage) {
    return (
      <PageSuspense>
        <ResetPasswordPage />
      </PageSuspense>
    );
  }

  if (cancelRecoveryPage) {
    return (
      <PageSuspense>
        <CancelRecoveryPage />
      </PageSuspense>
    );
  }

  if (auth === "loading") {
    return <AppLoading />;
  }

  if (auth === "anon" || !session) {
    return <LoginPage onSuccess={onLoginSuccess} notice={signInNotice} />;
  }

  // Before any join page: a consent needs an enrolled second factor, and
  // the address (with its query) is kept, so the join resumes after enrolling.
  if (needsSecondFactorEnrollment(session)) {
    return (
      <PageSuspense>
        <MfaEnrollDialog onEnrolled={refreshSession} onLoggedOut={onLogout} />
      </PageSuspense>
    );
  }

  if (join === "approve") {
    return (
      <PageSuspense>
        <JoinApprovePage
          onSignOut={async () => {
            // A failure reaches the page, which says so and stays signed in.
            await signOut();
            onLogout();
          }}
        />
      </PageSuspense>
    );
  }

  if (join === "clerk-approve") {
    return (
      <PageSuspense>
        <ClerkApprovePage
          onSignOut={async () => {
            // A failure reaches the page, which says so and stays signed in.
            await signOut();
            onLogout();
          }}
        />
      </PageSuspense>
    );
  }

  if (join === "player-approve") {
    return (
      <PageSuspense>
        <PlayerApprovePage
          onSignOut={async () => {
            // A failure reaches the page, which says so and stays signed in.
            await signOut();
            onLogout();
          }}
        />
      </PageSuspense>
    );
  }

  if (join === "connect-account") {
    return (
      <PageSuspense>
        <ConnectAccountPage
          onOpenSettings={() => openSettings("devices")}
          onSignOut={async () => {
            // A failure reaches the page, which says so and stays signed in.
            await signOut();
            onLogout();
          }}
        />
      </PageSuspense>
    );
  }

  if (join === "callback") {
    return (
      <PageSuspense>
        <JoinCallbackPage onOpenLibrary={() => openSettings("branches")} />
      </PageSuspense>
    );
  }

  if (join === "clerk-callback") {
    return (
      <PageSuspense>
        <ClerkCallbackPage onOpenLibrary={() => openSettings("linked")} />
      </PageSuspense>
    );
  }

  if (join === "link-callback") {
    return (
      <PageSuspense>
        <LinkCallbackPage onOpenAccount={() => openSettings("linked")} />
      </PageSuspense>
    );
  }

  if (welcome) {
    return (
      <PageSuspense>
        <WelcomeScreen
          defaultBranchName={welcome.defaultBranchName}
          onStartNew={() => {
            dismissWelcome();
            openSettings("patrons");
          }}
          onJoined={() => openSettings("branches")}
        />
      </PageSuspense>
    );
  }

  const canAcquire = session.can_acquire;
  const role = session.role;
  const nav = {
    view,
    onNavigate: (next: AppView) => navigate(next),
    defaultView: session.default_view,
    role,
    administersNodes: session.administers_nodes,
    user: session.user,
  };

  let page = (
    <LibraryPage
      // Someone else's layout and lists are read afresh when impersonation ends.
      key={session.impersonating?.user_id ?? "self"}
      onLogout={onLogout}
      canAcquire={canAcquire}
      nav={nav}
      role={role}
      elevated={session.elevated}
    />
  );
  const library = { canAcquire, canListen: canListenAs(role, session.elevated) };

  if (view === "accounts") {
    page = <AccountsPage onLogout={onLogout} nav={nav} role={role} />;
  } else if (view === "wishlist") {
    page = <WishlistPage onLogout={onLogout} nav={nav} elevated={session.elevated} />;
  } else if (view === "taste") {
    page = <TastePage onLogout={onLogout} nav={nav} />;
  } else if (view === "stats") {
    page = (
      <StatsPage
        // Someone else's stats are read afresh when impersonation ends.
        key={session.impersonating?.user_id ?? "self"}
        onLogout={onLogout}
        nav={nav}
        role={role}
        impersonating={session.impersonating != null}
      />
    );
  } else if (view === "settings") {
    page = (
      <SettingsPage
        route={stepUpProblem && settingsRoute.page === null ? { page: "account" } : settingsRoute}
        stepUpProblem={stepUpProblem}
        onOpen={(settings) => navigate("settings", settings)}
        onLogout={onLogout}
        onSessionExpired={onLogout}
        onSessionChange={refreshSession}
        nav={nav}
        role={role}
        session={session}
      />
    );
  } else if (view === "discover") {
    page = <DiscoverPage onLogout={onLogout} nav={nav} library={library} />;
  } else if (view === "status" && showStatusNav(role, session.administers_nodes)) {
    page = (
      <StatusPage
        onLogout={onLogout}
        nav={nav}
        onOpenBranches={() => navigate("settings", { page: "branches" })}
      />
    );
  } else if (view === "observability" && showObservabilityNav(role)) {
    page = <ObservabilityPage onLogout={onLogout} nav={nav} />;
  } else if (view === "activity" && showActivityNav(role)) {
    page = <ActivityPage onLogout={onLogout} nav={nav} />;
  }
  if (entity) {
    // A new identity (sign-in or impersonation) reads the page afresh.
    page = (
      <EntityPage
        key={`${entity.kind}:${entity.id}:${warmIdentity ?? ""}:${session.impersonating?.user_id ?? ""}`}
        route={entity}
        onLogout={onLogout}
        nav={nav}
        library={library}
      />
    );
  }

  const impersonatedRole = formatAuthRole(session.user?.role ?? session.role);

  return (
    <ServerCanContext.Provider value={serverCan}>
      <PreferencesProvider
        defaultView={session.default_view}
        viewer={viewer ?? ""}
        storedTasteMatch={storedTasteMatch}
        onDefaultViewChange={(v) => setSession((s) => (s ? { ...s, default_view: v } : s))}
      >
        <div className="flex h-full min-h-0 flex-col">
          {session.elevated ? (
            <div className="sticky top-0 z-40 flex shrink-0 items-center justify-between gap-3 bg-[#2f6b66] px-4 py-2 text-sm text-white">
              {/* Fixed colors in both themes, so the white text keeps AA contrast. */}
              <span>
                Owner elevation active
                {session.user?.display_name || session.user?.id ? (
                  <>
                    {" "}
                    for{" "}
                    <strong>
                      {session.user.display_name?.trim() || `user #${session.user.id}`}
                    </strong>
                  </>
                ) : null}
              </span>
              <Button
                type="button"
                variant="secondary"
                className="h-8 bg-white text-[#2f6b66] hover:bg-white/90"
                onClick={() => void onEndElevation()}
              >
                End elevation
              </Button>
            </div>
          ) : null}
          {session.impersonating ? (
            <div className="sticky top-0 z-40 flex shrink-0 items-center justify-between gap-3 bg-[#a33b28] px-4 py-2 text-sm text-white">
              <span>
                Impersonating{" "}
                <strong>
                  {session.impersonating.display_name?.trim() ||
                    `user #${session.impersonating.user_id}`}
                </strong>
                {impersonatedRole ? <> as {impersonatedRole}</> : null}
              </span>
              <Button
                type="button"
                variant="secondary"
                className="h-8 bg-white text-[#a33b28] hover:bg-white/90"
                onClick={() => void onStopImpersonate()}
              >
                Stop
              </Button>
            </div>
          ) : null}
          <EntityNavContext.Provider value={openEntity}>
            <BookNavContext.Provider value={openBook}>
              <div className="min-h-0 flex-1 overflow-hidden">
                {/* Kept behind a book, so Back finds its results and place again. */}
                {book && !behindBook ? null : (
                  <div key={pageRun} hidden={bookOpen} className="h-full">
                    <PageSuspense>{page}</PageSuspense>
                  </div>
                )}
                {book ? (
                  <PageSuspense>
                    <BookPage
                      // As for a series page: a new identity reads it afresh.
                      key={`${pathForBook(book.route)}:${viewer}`}
                      route={book.route}
                      seed={book.seenBy === viewer ? book.seed : null}
                      nav={nav}
                      role={role}
                      library={library}
                      onBack={leaveBook}
                      onSearch={searchFromBook}
                      onLogout={onLogout}
                    />
                  </PageSuspense>
                ) : null}
              </div>
              {/* Below every screen, so a book keeps playing while moving between them. */}
              <PlayerBar />
            </BookNavContext.Provider>
          </EntityNavContext.Provider>
          <AppTabBar view={view} onNavigate={(next) => navigate(next)} />
        </div>
      </PreferencesProvider>
    </ServerCanContext.Provider>
  );
}
