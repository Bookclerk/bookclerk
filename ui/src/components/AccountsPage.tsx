import { useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { PageHeading } from "@/components/PageHeading";
import { LibraryStoresSection } from "@/components/LibraryStoresSection";
import { AddStoreCard, StoreAccountCard, STORE_CARD_GRID } from "@/components/StoreCards";
import { Button } from "@/components/ui/button";
import {
  portalConnections,
  portalRevokeConnection,
  portalSourceLogin,
  portalSourceOauthStart,
  portalSources,
  signOut,
  type AuthRole,
  type PortalConnection,
  type PortalConnections,
  type PortalSource,
} from "@/lib/api";
import { fetchClerkCards, type ClerkCardView } from "@/lib/clerk";
import {
  MAX_KEPT_EDITS,
  withEditsSince,
  type ConnectionEdit,
  type ConnectionPatch,
} from "@/lib/connectionEdits";
import {
  addConnectionsToLibrary,
  connectionsAddedLine,
  disconnectConnection,
  fetchBranchSharing,
  type BranchLinkView,
} from "@/lib/join";
import { isDesktopWindow } from "@/lib/desktop";
import { useLiveRefresh } from "@/lib/live";
import { openInBrowser } from "@/lib/openInBrowser";
import { accountStoreName } from "@/lib/storeAccounts";
import { activeConnections, connectedLine, signInEnded, type StoreSignIn } from "@/lib/storeSignIn";
import { cn, pageHeaderClass, pageWidthClass } from "@/lib/utils";
import { useKeyChanged, useLoadOn } from "@/lib/hooks";

/**
 * The host name of a library's origin, for buttons and messages.
 *
 * @param link - A library this server is a branch of.
 * @returns Its host name, or the origin when it does not parse.
 */
function libraryName(link: BranchLinkView): string {
  try {
    return new URL(link.owner_origin).host;
  } catch {
    return link.owner_origin;
  }
}

/** A sign-in this page opened in another tab. */
interface PageSignIn extends StoreSignIn {
  /**
   * The store's sign-in page, for the link beside it, or `null` in the
   * desktop window, whose page works once and opened in the system browser.
   */
  url: string | null;
}

/**
 * Storefront Accounts page — connect and revoke linked sources.
 *
 * @param props - Logout handler, nav props, and optional session role.
 */
export function AccountsPage({
  onLogout,
  nav,
  role,
}: {
  onLogout: () => void;
  nav: AppNavProps;
  role?: AuthRole;
}) {
  // Null until the first sources read answers, so the page shows a loading
  // line rather than "No storefront plugin is deployed" while it loads.
  const [sources, setSources] = useState<PortalSource[] | null>(null);
  const [connections, setConnections] = useState<PortalConnection[]>([]);
  const [error, setError] = useState<string | null>(null);
  // The first read starts as the panel mounts.
  const [busy, setBusy] = useState(true);
  // Setting saves in flight, so the page is not refreshed under one.
  const [saves, setSaves] = useState(0);
  // Every setting change this page applies, numbered, so a
  // connections read that started before one keeps the rest of its list
  // but never puts the old setting back.
  const localEdits = useRef<{ seq: number; edits: ConnectionEdit[] }>({ seq: 0, edits: [] });
  // The browser sign-in this page started in another tab, until it ends.
  const [signIn, setSignIn] = useState<PageSignIn | null>(null);
  // Connections reads, numbered as they start: an answer older than the one
  // shown is dropped, since live reads and the page's own can overlap.
  const reads = useRef({ started: 0, shown: 0 });
  // The libraries this server is a branch of, for "Add to <library>" and
  // "Revoke everywhere"; empty when it is nobody's branch or the session
  // may not read them (only the person a branch belongs to may use them).
  const [libraries, setLibraries] = useState<BranchLinkView[]>([]);
  // The libraries this install is a clerk of, whose stores are connected
  // from here; empty for everyone but the operator and Owners.
  const [cards, setCards] = useState<ClerkCardView[]>([]);
  const [round, setRound] = useState(0);
  const [notice, setNotice] = useState<string | null>(null);
  // Every library user links their own store accounts; only the operator
  // (a token, not a user) cannot.
  const canConnect = role === "owner" || role === "administrator" || role === "member";

  /** Starts a numbered connections read; `apply` shows it unless a newer one is up. */
  function readConnections() {
    reads.current.started += 1;
    const seq = reads.current.started;
    // A setting changed here while the read runs wins over what it returns.
    const editsAt = localEdits.current.seq;
    return {
      answer: portalConnections(),
      apply(list: PortalConnections) {
        if (seq < reads.current.shown) return;
        reads.current.shown = seq;
        setConnections(withEditsSince(list.connections, localEdits.current.edits, editsAt));
        const ended = signIn && signInEnded(signIn, list, seq);
        if (ended) {
          // Unless another one was started while this read ran.
          setSignIn((current) => (current === signIn ? null : current));
          setNotice(ended);
        }
      },
    };
  }

  /**
   * Re-reads the connections when the library says they changed. Quiet: the
   * page stays usable, and a failed read keeps what is shown for the next one.
   */
  async function readChanged() {
    const { answer, apply } = readConnections();
    try {
      apply(await answer);
    } catch {
      // The page's own reads report errors.
    }
  }
  // While a sign-in is open in another tab the page also asks every 5
  // seconds, so one missed update or failed read never leaves it waiting.
  useLiveRefresh(["accounts"], readChanged, {
    pollMs: signIn ? 5_000 : 60_000,
    openPollMs: signIn ? 5_000 : undefined,
    enabled: canConnect,
  });

  async function read() {
    // The reads are independent, so they run at once; their results
    // are applied in the old order, and a failed sources read still wins.
    const sourcesRead = portalSources();
    const librariesRead =
      role === "owner"
        ? fetchBranchSharing().then(
            (links) => links.libraries.filter((link) => link.state === "active"),
            () => [],
          )
        : Promise.resolve([]);
    const cardsRead =
      role === "owner" || role === "operator"
        ? fetchClerkCards().then(
            (held) => held.cards.filter((card) => card.state === "active"),
            () => [],
          )
        : Promise.resolve([]);
    const { answer, apply } = readConnections();
    const connectionsRead = answer.then(
      (conns) => ({ ok: true as const, conns }),
      (err: unknown) => ({ ok: false as const, err }),
    );
    try {
      const src = await sourcesRead;
      setSources(src);
      setLibraries(await librariesRead);
      const held = await cardsRead;
      setCards(held);
      setRound((current) => current + 1);
      const conns = await connectionsRead;
      if (conns.ok) {
        apply(conns.conns);
      } else {
        setConnections([]);
        if (!canConnect) {
          // A clerk's own computer: its stores are the library's, below.
          if (held.length > 0) return;
          setError(
            "Store linking requires a user session. Sign in with a claim ticket or integration account (operators cannot connect stores).",
          );
        } else {
          throw conns.err;
        }
      }
    } catch (err) {
      // A failed first read leaves `sources` null: the error says what went
      // wrong, and "No storefront plugin" stays for a list that came back empty.
      setError(err instanceof Error ? err.message : "Failed to load accounts");
    } finally {
      setBusy(false);
    }
  }

  /** Applies one setting change to a connection and records it for reads in flight. */
  function applyEdit(connection: PortalConnection, patch: ConnectionPatch) {
    const log = localEdits.current;
    log.seq += 1;
    log.edits = [
      ...log.edits.slice(-(MAX_KEPT_EDITS - 1)),
      {
        seq: log.seq,
        plugin_key: connection.plugin_key,
        account_id: connection.account_id,
        patch,
      },
    ];
    setConnections((list) => withEditsSince(list, [log.edits[log.edits.length - 1]], log.seq - 1));
  }

  /** Reads again, showing the read in progress. */
  function refresh() {
    setError(null);
    setBusy(true);
    return read();
  }

  // A change of effective role (impersonation starting or stopping) reads again.
  const roleChanged = useKeyChanged(role);
  if (roleChanged) {
    setError(null);
    setSignIn(null);
    setBusy(true);
  }
  useLoadOn(role, read);

  /** Connects a store by email and password; answers whether it worked. */
  async function onPasswordLogin(
    source: PortalSource,
    credentials: { email: string; password: string },
  ): Promise<boolean> {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await portalSourceLogin(source.id, credentials);
      setNotice(connectedLine(source.name));
      await refresh();
      return true;
    } catch (err) {
      setError(err instanceof Error ? err.message : "Login failed");
      setBusy(false);
      return false;
    }
  }

  async function onOauthStart(source: PortalSource) {
    setBusy(true);
    setError(null);
    setNotice(null);
    setSignIn(null);
    try {
      // The connections as they are now, to tell a new one by; the page's own
      // list is empty after a failed read.
      const { answer, apply } = readConnections();
      const [list, res] = await Promise.all([answer, portalSourceOauthStart(source.id)]);
      apply(list);
      setSignIn({
        sourceId: source.id,
        name: source.name,
        url: isDesktopWindow() ? null : res.url,
        before: activeConnections(list.connections, source.id),
        startedAt: reads.current.started,
      });
      await openInBrowser(res.url);
    } catch (err) {
      setSignIn(null);
      setError(err instanceof Error ? err.message : "OAuth start failed");
    } finally {
      setBusy(false);
    }
  }

  async function onRevoke(connection: PortalConnection) {
    if (!window.confirm("Revoke store credentials? Acquired books are kept.")) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await portalRevokeConnection(
        connection.plugin_key || connection.source,
        connection.account_id,
      );
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Revoke failed");
      setBusy(false);
    }
  }

  async function onAddTo(link: BranchLinkView, connection: PortalConnection) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const report = await addConnectionsToLibrary(link.library_id, [
        {
          plugin_key: connection.plugin_key || connection.source,
          account_id: connection.account_id,
        },
      ]);
      setNotice(connectionsAddedLine(libraryName(link), report));
    } catch (err) {
      setError(err instanceof Error ? err.message : "Adding the connection failed");
    } finally {
      setBusy(false);
    }
  }

  async function onRevokeEverywhere(connection: PortalConnection) {
    if (
      !window.confirm(
        "Revoke this store connection here and in every library it was added to? Acquired books are kept.",
      )
    ) {
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const result = await disconnectConnection(
        connection.plugin_key || connection.source,
        connection.account_id,
        true,
      );
      if (result.unreached.length > 0) {
        const names = libraries
          .filter((link) => result.unreached.includes(link.library_id))
          .map(libraryName);
        setNotice(
          `Revoked here. Couldn't reach ${names.join(", ") || "some libraries"}; revoke it there too.`,
        );
      }
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Revoke failed");
      setBusy(false);
    }
  }

  // An install that is only a clerk has no stores or connections of its own.
  const clerkOnly = cards.length > 0 && sources?.length === 0 && connections.length === 0;

  async function onSignOut() {
    await signOut();
    onLogout();
  }

  return (
    <div className="flex h-full flex-col">
      <header className={pageHeaderClass}>
        <div className={pageWidthClass}>
          <AppTopBar nav={nav} onSignOut={onSignOut} />
        </div>
      </header>

      <div className="min-h-0 flex-1 overflow-auto">
        <main className={cn("flex w-full flex-col gap-8 px-4 py-6 sm:px-5", pageWidthClass)}>
          <PageHeading
            title="Accounts"
            actions={
              <Button
                variant="secondary"
                onClick={() => void refresh()}
                disabled={busy || saves > 0}
              >
                <RefreshCw className="h-4 w-4" />
                Refresh
              </Button>
            }
          >
            <p className="text-sm text-ink/70">
              Your accounts at the bookstores. Books already in the library stay when you revoke
              one.
            </p>
          </PageHeading>

          {error ? (
            <p className="text-sm font-medium text-brick-text" role="alert">
              {error}
            </p>
          ) : null}
          {notice ? (
            <p className="text-sm text-ink/70" role="status">
              {notice}
            </p>
          ) : null}

          {cards.map((card) => (
            <LibraryStoresSection key={card.library_id} card={card} round={round} />
          ))}

          {clerkOnly ? null : (
            <div className="grid items-start gap-8 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
              <section className="space-y-3" aria-labelledby="accounts-connected">
                <h2 id="accounts-connected" className="font-display text-xl font-semibold text-ink">
                  Connected
                </h2>
                {connections.length === 0 ? (
                  <p className="text-sm text-ink/70">No store connections yet.</p>
                ) : (
                  <ul className={STORE_CARD_GRID}>
                    {connections.map((c) => (
                      <StoreAccountCard
                        key={`${c.plugin_key}:${c.account_id}`}
                        connection={c}
                        name={accountStoreName(c, sources ?? [])}
                        libraries={libraries.map((link) => ({
                          id: link.library_id,
                          name: libraryName(link),
                        }))}
                        busy={busy}
                        onAddTo={(id) => {
                          const link = libraries.find((library) => library.library_id === id);
                          if (link) void onAddTo(link, c);
                        }}
                        onRevoke={() => void onRevoke(c)}
                        onRevokeEverywhere={() => void onRevokeEverywhere(c)}
                        onSaving={(saving) => setSaves((n) => n + (saving ? 1 : -1))}
                        onChanged={(patch) => applyEdit(c, patch)}
                      />
                    ))}
                  </ul>
                )}
              </section>

              <section className="space-y-3" aria-labelledby="accounts-add">
                <h2 id="accounts-add" className="font-display text-xl font-semibold text-ink">
                  Add a bookstore
                </h2>
                {sources === null ? (
                  error ? null : (
                    <p className="text-sm text-ink/70" role="status" aria-busy="true">
                      Loading stores…
                    </p>
                  )
                ) : sources.length === 0 ? (
                  <p className="text-sm text-ink/70">
                    No storefront plugin is deployed on this node.
                  </p>
                ) : (
                  <ul className={STORE_CARD_GRID}>
                    {sources.map((s) => (
                      <AddStoreCard
                        key={s.id}
                        name={s.name}
                        brand={s.brand}
                        auth={s.auth === "oauth" ? "browser" : "password"}
                        disabled={busy || !canConnect}
                        onBrowserSignIn={() => void onOauthStart(s)}
                        onPassword={(credentials) => onPasswordLogin(s, credentials)}
                      >
                        {signIn?.sourceId === s.id ? (
                          <p className="text-sm text-ink/70" role="status">
                            {signIn.url === null ? (
                              "Finish signing in in your browser and this page updates by itself."
                            ) : (
                              <>
                                Finish signing in in the new tab and this page updates by itself, or{" "}
                                <a
                                  href={signIn.url}
                                  target="_blank"
                                  rel="noreferrer"
                                  className="text-teal-text underline"
                                >
                                  open {s.name} login
                                </a>
                                .
                              </>
                            )}
                          </p>
                        ) : null}
                      </AddStoreCard>
                    ))}
                  </ul>
                )}
              </section>
            </div>
          )}
        </main>
      </div>
    </div>
  );
}
