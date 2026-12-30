import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { ChevronLeft } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { PluginConsentDialog } from "@/components/PluginConsentDialog";
import { AccountPage } from "@/components/settings/AccountPage";
import { BranchesPage } from "@/components/settings/BranchesPage";
import { DevicesPage } from "@/components/settings/DevicesPage";
import { FocusedRowContext, type FocusedRow } from "@/components/settings/focusedRow";
import { FilesPage } from "@/components/settings/FilesPage";
import { GettingPage } from "@/components/settings/GettingPage";
import { LibraryNotificationsPage } from "@/components/settings/LibraryNotificationsPage";
import { MessagesPage } from "@/components/settings/MessagesPage";
import { OtherLibrariesPage } from "@/components/settings/OtherLibrariesPage";
import { PatronNotificationsPage } from "@/components/settings/PatronNotificationsPage";
import { PatronPage } from "@/components/settings/PatronPage";
import { PatronsPage } from "@/components/settings/PatronsPage";
import { PluginPage } from "@/components/settings/PluginPage";
import { PluginsPage } from "@/components/settings/PluginsPage";
import { ReportsPage } from "@/components/settings/ReportsPage";
import { LookPage } from "@/components/settings/LookPage";
import { RulesPage } from "@/components/settings/RulesPage";
import { ServerPage } from "@/components/settings/ServerPage";
import { SettingsIndex, SettingsNav } from "@/components/settings/SettingsNav";
import { SignInPage } from "@/components/settings/SignInPage";
import { usePlugins } from "@/components/settings/usePlugins";
import { useServerSettings } from "@/components/settings/useServerSettings";
import { usePendingRecoveries } from "@/components/settings/usePendingRecoveries";
import {
  endElevate,
  isApiError,
  listSessions,
  listUsers,
  revokeSession,
  signOut,
  type AuthRole,
  type AuthSession,
  type ListedSession,
  type ListedUser,
} from "@/lib/api";
import { inAppClick } from "@/lib/links";
import { pluginConsentKey, pluginOn } from "@/lib/plugins";
import {
  canSeeSettingsPage,
  pathForSettings,
  settingsAccess,
  type SettingsPageId,
  type SettingsRoute,
} from "@/lib/settingsPages";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { useKeyChanged, useLoadOn } from "@/lib/hooks";
import type { StepUpProblem } from "@/lib/stepUp";

/** Why a read failed, or `fallback` when nobody says. */
function failureMessage(reason: unknown, fallback: string): string {
  return reason instanceof Error ? reason.message : fallback;
}

/**
 * Settings: the navigation with its search box, and the page the address
 * names. A phone shows the list of pages at `/settings` and one page at a
 * time under it; a wider screen shows both side by side.
 *
 * @param props - `route` is the page from the address and `onOpen` opens
 *   another; `stepUpProblem` says why an operator sign-in through an
 *   identity provider was refused, if one just was.
 */
export function SettingsPage({
  onLogout,
  onSessionExpired,
  onSessionChange,
  nav,
  role,
  session,
  route,
  stepUpProblem,
  onOpen,
}: {
  onLogout: () => void;
  onSessionExpired: () => void;
  onSessionChange?: () => void | Promise<void>;
  nav: AppNavProps;
  role?: AuthRole;
  session?: AuthSession | null;
  route: SettingsRoute;
  stepUpProblem: StepUpProblem | null;
  onOpen: (route: SettingsRoute) => void;
}) {
  const [users, setUsers] = useState<ListedUser[]>([]);
  // False until the first user list arrives, so the panel shows that it is
  // loading rather than an empty list.
  const [usersLoaded, setUsersLoaded] = useState(false);
  const [usersError, setUsersError] = useState<string | null>(null);
  const [sessions, setSessions] = useState<ListedSession[]>([]);
  const [sessionsBusy, setSessionsBusy] = useState(false);
  const [sessionsError, setSessionsError] = useState<string | null>(null);

  const access = useMemo(() => settingsAccess(role, session), [role, session]);
  const showUserAdmin = access.managesPatrons;
  const showBootstrap = access.operator && usersLoaded && !usersError && users.length === 0;
  const server = useServerSettings(access.operator, onSessionExpired);
  const plugins = usePlugins(server, onSessionExpired);
  const recoveries = usePendingRecoveries(showUserAdmin);
  // The bare address shows Your account beside the navigation, and so does
  // a page this session may not see (a role change, a setting turned off).
  const page: SettingsPageId =
    route.page !== null && canSeeSettingsPage(route.page, access) ? route.page : "account";

  const [focusedRow, setFocusedRow] = useState<FocusedRow>({ row: null, request: 0 });
  const scroller = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLElement>(null);
  const address = pathForSettings(route);
  const shownAddress = useRef(address);
  // Each page starts at its top. Before the page's own effects, so a row
  // found by the search box still scrolls to itself.
  useLayoutEffect(() => {
    if (shownAddress.current === address) return;
    scroller.current?.scrollTo({ top: 0 });
  }, [address]);
  // On a phone the link that was pressed is gone, and with it the keyboard's
  // and the screen reader's place, so the page takes it.
  useEffect(() => {
    if (shownAddress.current === address) return;
    shownAddress.current = address;
    const active = document.activeElement;
    const lost = !(active instanceof HTMLElement) || active === document.body;
    if (lost || active.getClientRects().length === 0) content.current?.focus();
  }, [address]);

  /**
   * Opens a page.
   *
   * @param next - The page.
   * @param row - The row to open on it, from the search box.
   */
  function openPage(next: SettingsPageId, row?: string): void {
    setFocusedRow((current) => ({ row: row ?? null, request: current.request + 1 }));
    onOpen({ page: next });
  }

  const elevation =
    session?.elevated && session.user && !session.impersonating
      ? { until: sessions.find((row) => row.is_current && row.elevated)?.expires_at ?? null }
      : null;

  async function onEndElevation() {
    try {
      await endElevate();
    } catch {
      // It may have ended by itself; reading the session again shows which.
    }
    await onSessionChange?.();
  }

  const waiting = new Set<SettingsPageId>();
  if (session?.second_factor?.required && !session.second_factor.enrolled) waiting.add("account");
  if (recoveries.pending.length > 0) waiting.add("patrons");
  if (
    server.settings?.plugins.some(
      (plugin) => pluginOn(plugin) && plugins.consents[pluginConsentKey(plugin)]?.covered === false,
    )
  ) {
    waiting.add("plugins");
  }

  const read = useCallback(async () => {
    const [listedUsers, listedSessions] = await Promise.allSettled([
      showUserAdmin ? listUsers() : Promise.resolve([]),
      listSessions(),
    ]);
    const refused = [listedUsers, listedSessions].some(
      (result) =>
        result.status === "rejected" && isApiError(result.reason) && result.reason.status === 401,
    );
    if (refused) {
      onSessionExpired();
      return;
    }
    setUsers(listedUsers.status === "fulfilled" ? listedUsers.value : []);
    setUsersError(
      listedUsers.status === "rejected"
        ? failureMessage(listedUsers.reason, "Patrons could not be loaded")
        : null,
    );
    setUsersLoaded(true);
    setSessions(listedSessions.status === "fulfilled" ? listedSessions.value : []);
    setSessionsError(
      listedSessions.status === "rejected"
        ? failureMessage(listedSessions.reason, "Failed to load sessions")
        : null,
    );
  }, [onSessionExpired, showUserAdmin]);

  // Read again when the reader's role changes what the pages show.
  const readChanged = useKeyChanged(showUserAdmin);
  if (readChanged) setUsersLoaded(false);
  // The sessions also say until when operator access lasts.
  useLoadOn(`${showUserAdmin} ${Boolean(session?.elevated)}`, read);

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  async function reloadUsers() {
    if (!showUserAdmin) return;
    setUsersError(null);
    setUsers(await listUsers());
  }

  async function reloadSessions() {
    setSessionsError(null);
    setSessions(await listSessions());
  }

  async function onRefreshSessions() {
    setSessionsBusy(true);
    try {
      await reloadSessions();
    } catch (err) {
      setSessionsError(err instanceof Error ? err.message : "Failed to load sessions");
    } finally {
      setSessionsBusy(false);
    }
  }

  async function onRevokeSession(id: number) {
    setSessionsBusy(true);
    setSessionsError(null);
    try {
      await revokeSession(id);
      await Promise.all([reloadSessions(), onSessionChange?.()]);
    } catch (err) {
      setSessionsError(err instanceof Error ? err.message : "Session revoke failed");
    } finally {
      setSessionsBusy(false);
    }
  }

  async function onRevokeOtherSessions() {
    const others = sessions.filter((row) => !row.is_current);
    if (others.length === 0) return;
    setSessionsBusy(true);
    setSessionsError(null);
    try {
      // Each revoke is its own request; none depends on another.
      await Promise.all(others.map((row) => revokeSession(row.id)));
      await Promise.all([reloadSessions(), onSessionChange?.()]);
    } catch (err) {
      setSessionsError(err instanceof Error ? err.message : "Session revoke failed");
    } finally {
      setSessionsBusy(false);
    }
  }

  /** The page itself. */
  function renderPage(): ReactNode {
    switch (page) {
      case "account":
        return (
          <AccountPage
            key={session?.user?.id ?? "operator"}
            session={session ?? null}
            elevatedUntil={elevation?.until ?? null}
            stepUpProblem={stepUpProblem}
            onSessionChange={onSessionChange}
            onDeleted={async () => {
              // The account and its sessions are gone, so a sign-out that
              // fails here is not a failed deletion.
              await signOut().catch(() => undefined);
              onLogout();
            }}
          />
        );
      case "devices":
        return (
          <DevicesPage
            ownAccount={access.ownAccount}
            sessions={sessions}
            busy={sessionsBusy}
            error={sessionsError}
            onRefresh={() => void onRefreshSessions()}
            onRevoke={(id) => void onRevokeSession(id)}
            onRevokeOthers={() => void onRevokeOtherSessions()}
          />
        );
      case "notifications":
        return <PatronNotificationsPage key={session?.user?.id} />;
      case "linked":
        return <OtherLibrariesPage access={access} onSessionExpired={onSessionExpired} />;
      case "patrons":
        return route.patronId === undefined ? (
          <PatronsPage
            users={users}
            setUsers={setUsers}
            loading={!usersLoaded}
            loadError={usersError}
            firstOwner={showBootstrap}
            session={session ?? null}
            recoveries={recoveries}
            onOpenPatron={(patronId) => onOpen({ page: "patrons", patronId })}
            onUsersChanged={reloadUsers}
          />
        ) : (
          <PatronPage
            key={route.patronId}
            patronId={route.patronId}
            users={users}
            setUsers={setUsers}
            loading={!usersLoaded}
            loadError={usersError}
            access={access}
            session={session ?? null}
            onOpenPatrons={() => onOpen({ page: "patrons" })}
            onSessionChange={onSessionChange}
            onUsersChanged={reloadUsers}
          />
        );
      case "rules":
        return <RulesPage access={access} />;
      case "look":
        return <LookPage />;
      case "signin":
        return <SignInPage access={access} />;
      case "messages":
        return <MessagesPage />;
      case "files":
        return <FilesPage server={server} />;
      case "channels":
        return <LibraryNotificationsPage />;
      case "branches":
        return (
          <BranchesPage
            access={access}
            canAddOwn={role !== "operator" && Boolean(session?.user)}
            onSessionExpired={onSessionExpired}
          />
        );
      case "getting":
        return <GettingPage server={server} onOpenAccounts={() => nav.onNavigate("accounts")} />;
      case "plugins":
        return route.plugin === undefined ? (
          <PluginsPage
            server={server}
            plugins={plugins}
            onOpenPlugin={(plugin) => onOpen({ page: "plugins", plugin })}
          />
        ) : (
          <PluginPage
            pluginId={route.plugin}
            server={server}
            plugins={plugins}
            onOpenPlugins={() => onOpen({ page: "plugins" })}
            onOpenActivity={() => nav.onNavigate("activity")}
            onSessionExpired={onSessionExpired}
          />
        );
      case "server":
        return <ServerPage server={server} />;
      case "reports":
        return <ReportsPage server={server} />;
    }
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      {/* A size container, so the navigation can be as tall as what shows, and
          the place its hidden texts are held, so they cannot stretch the
          document. */}
      <div ref={scroller} className="relative min-h-0 flex-1 overflow-auto [container-type:size]">
        <div
          className={cn("flex w-full px-4 py-5 sm:px-5 md:gap-8 md:py-7 lg:gap-14", pageWidthClass)}
        >
          <div className="sticky top-7 hidden max-h-[calc(100cqh-3.5rem)] w-59 shrink-0 self-start overflow-y-auto md:block">
            <SettingsNav
              current={page}
              access={access}
              waiting={waiting}
              elevation={elevation}
              onEndElevation={() => void onEndElevation()}
              onOpen={openPage}
            />
          </div>
          {route.page === null ? (
            <div className="min-w-0 flex-1 md:hidden">
              <SettingsIndex
                access={access}
                waiting={waiting}
                elevation={elevation}
                onEndElevation={() => void onEndElevation()}
                onOpen={openPage}
              />
            </div>
          ) : null}
          <main
            ref={content}
            tabIndex={-1}
            className={cn(
              "@container min-w-0 flex-1 outline-none",
              route.page === null && "hidden md:block",
            )}
          >
            {route.page !== null && route.patronId === undefined && route.plugin === undefined ? (
              <a
                href={pathForSettings({ page: null })}
                onClick={inAppClick(() => onOpen({ page: null }))}
                className="-ml-1 mb-1 inline-flex min-h-10 items-center gap-1 rounded-sm pr-3 text-base font-semibold text-ink hover:text-teal-text focus-visible:outline-2 focus-visible:outline-teal md:hidden"
              >
                <ChevronLeft className="h-5 w-5" aria-hidden />
                Settings
              </a>
            ) : null}
            <div className="flex flex-col gap-6.5 @min-[80rem]:block @min-[80rem]:columns-2 @min-[80rem]:gap-16 @min-[80rem]:[&>*]:mb-6.5 @min-[80rem]:[&>*]:break-inside-avoid @min-[80rem]:[&>*:first-child]:[column-span:all]">
              <FocusedRowContext value={focusedRow}>{renderPage()}</FocusedRowContext>
            </div>
          </main>
        </div>
      </div>

      {plugins.prompt ? (
        <PluginConsentDialog
          consent={plugins.prompt.consent}
          busy={plugins.approving}
          error={plugins.promptError}
          onCancel={plugins.closeConsent}
          onApprove={plugins.approve}
        />
      ) : null}
    </div>
  );
}
