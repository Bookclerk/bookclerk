import { useRef, useState, type FormEvent } from "react";
import { Link2, RefreshCw, Share2, Unlink } from "lucide-react";
import type { AppNavProps } from "@/components/AppNav";
import { AppTopBar } from "@/components/AppTopBar";
import { ConnectionPace } from "@/components/ConnectionPace";
import { ConnectionPersonalSync } from "@/components/ConnectionPersonalSync";
import { LibraryStoresSection } from "@/components/LibraryStoresSection";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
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
import { activeConnections, connectedLine, signInEnded, type StoreSignIn } from "@/lib/storeSignIn";
import { cn, pageWidthClass } from "@/lib/utils";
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
  // Pace saves in flight, so the page is not refreshed under one.
  const [paceSaves, setPaceSaves] = useState(0);
  // Every pace or store-sync change this page applies, numbered, so a
  // connections read that started before one keeps the rest of its list
  // but never puts the old setting back.
  const localEdits = useRef<{ seq: number; edits: ConnectionEdit[] }>({ seq: 0, edits: [] });
  const [openSource, setOpenSource] = useState<string | null>(null);
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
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

  async function onPasswordLogin(e: FormEvent, source: PortalSource) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await portalSourceLogin(source.id, {
        email: email.trim(),
        password,
      });
      setEmail("");
      setPassword("");
      setOpenSource(null);
      setNotice(connectedLine(source.name));
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Login failed");
      setBusy(false);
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
      setOpenSource(null);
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
      <header className="sticky top-0 z-10 border-b border-ink/10 bg-paper/85 px-3 py-3 backdrop-blur-md sm:px-5">
        <div className={pageWidthClass}>
          <AppTopBar
            nav={nav}
            onSignOut={onSignOut}
            actions={
              <Button
                variant="secondary"
                onClick={() => void refresh()}
                disabled={busy || paceSaves > 0}
              >
                <RefreshCw className="h-4 w-4" />
                Refresh
              </Button>
            }
          />
        </div>
      </header>

      <div className="min-h-0 flex-1 overflow-auto">
        <main className={cn("flex w-full flex-col gap-8 px-4 py-6 sm:px-5", pageWidthClass)}>
          <div className="space-y-1">
            <h1 className="font-display text-2xl font-semibold tracking-tight text-ink">
              Accounts
            </h1>
            <p className="text-sm text-ink/70">
              Link bookstore accounts. Acquired books stay when you revoke.
            </p>
          </div>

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
            <section className="space-y-3">
              <h2 className="text-lg font-semibold text-ink">Bookstore sources</h2>
              {sources === null ? (
                error ? null : (
                  <p className="text-sm text-ink/70" role="status" aria-busy="true">
                    Loading sources…
                  </p>
                )
              ) : sources.length === 0 ? (
                <p className="text-sm text-ink/70">
                  No storefront plugin is deployed on this node.
                </p>
              ) : (
                <ul className="divide-y divide-ink/10 bg-card">
                  {sources.map((s) => {
                    const open = openSource === s.id;
                    return (
                      <li key={s.id} className="px-3 py-3">
                        <div className="flex flex-wrap items-center justify-between gap-2">
                          <div className="flex items-center gap-3">
                            {s.brand.logo ? (
                              <img
                                src={s.brand.logo}
                                alt=""
                                className="h-8 w-8 rounded bg-white object-contain p-0.5"
                              />
                            ) : (
                              <div className="flex h-8 w-8 items-center justify-center rounded bg-fold text-xs font-semibold">
                                {s.name.slice(0, 2)}
                              </div>
                            )}
                            <div>
                              <p className="font-medium text-ink">{s.name}</p>
                              <p className="text-xs text-ink/70">
                                {s.auth === "oauth" ? "OAuth" : "Email & password"} · {s.id}
                              </p>
                            </div>
                          </div>
                          <Button
                            variant="secondary"
                            disabled={busy || !canConnect}
                            onClick={() => {
                              if (s.auth === "oauth") {
                                void onOauthStart(s);
                              } else {
                                setOpenSource(open ? null : s.id);
                              }
                            }}
                          >
                            <Link2 className="h-4 w-4" />
                            Connect
                          </Button>
                        </div>
                        {open && s.auth === "password" ? (
                          <form
                            className="mt-3 grid gap-2 sm:grid-cols-[1fr_1fr_auto]"
                            onSubmit={(e) => void onPasswordLogin(e, s)}
                          >
                            <Input
                              type="email"
                              placeholder="Email"
                              value={email}
                              onChange={(e) => setEmail(e.target.value)}
                              autoComplete="username"
                              required
                            />
                            <Input
                              type="password"
                              placeholder="Password"
                              value={password}
                              onChange={(e) => setPassword(e.target.value)}
                              autoComplete="current-password"
                              required
                            />
                            <Button type="submit" disabled={busy}>
                              Save login
                            </Button>
                          </form>
                        ) : null}
                        {signIn?.sourceId === s.id ? (
                          <p className="mt-2 text-sm text-ink/70" role="status">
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
                      </li>
                    );
                  })}
                </ul>
              )}
            </section>
          )}

          {clerkOnly ? null : (
            <section className="space-y-3">
              <h2 className="text-lg font-semibold text-ink">Connections</h2>
              {connections.length === 0 ? (
                <p className="text-sm text-ink/70">No store connections yet.</p>
              ) : (
                <ul className="divide-y divide-ink/10 bg-card">
                  {connections.map((c) => (
                    <li
                      key={`${c.plugin_key}:${c.account_id}`}
                      className="flex flex-wrap items-center justify-between gap-2 px-3 py-3"
                    >
                      <div className="flex items-center gap-3">
                        {c.brand?.logo ? (
                          <img
                            src={c.brand.logo}
                            alt=""
                            className="h-7 w-7 rounded bg-white object-contain p-0.5"
                          />
                        ) : null}
                        <div>
                          <p className="font-medium text-ink">{c.label || c.account_id}</p>
                          <p className="text-xs text-ink/70">
                            {c.source} · {c.connection_status}
                            {!c.source_enabled ? " · source not deployed on this node" : ""}
                          </p>
                        </div>
                      </div>
                      {/* Every listed connection is still linked, so Revoke stays
                        available: a revoke whose cleanup failed leaves the
                        account marked revoked but linked, and retrying it
                        finishes the cleanup. */}
                      <div className="flex flex-wrap items-center gap-1">
                        {libraries.map((link) => (
                          <Button
                            key={link.library_id}
                            variant="secondary"
                            disabled={busy}
                            onClick={() => void onAddTo(link, c)}
                          >
                            <Share2 className="h-4 w-4" />
                            Add to {libraryName(link)}
                          </Button>
                        ))}
                        <Button variant="ghost" disabled={busy} onClick={() => void onRevoke(c)}>
                          <Unlink className="h-4 w-4" />
                          {libraries.length > 0 ? "Revoke here" : "Revoke"}
                        </Button>
                        {libraries.length > 0 ? (
                          <Button
                            variant="ghost"
                            disabled={busy}
                            onClick={() => void onRevokeEverywhere(c)}
                          >
                            <Unlink className="h-4 w-4" />
                            Revoke everywhere
                          </Button>
                        ) : null}
                      </div>
                      <ConnectionPace
                        connection={c}
                        busy={busy}
                        onSavingChange={(saving) => setPaceSaves((n) => n + (saving ? 1 : -1))}
                        onChanged={(pace) => applyEdit(c, { pace })}
                      />
                      <ConnectionPersonalSync
                        connection={c}
                        busy={busy}
                        onChanged={(personal_sync) => applyEdit(c, { personal_sync })}
                      />
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )}
        </main>
      </div>
    </div>
  );
}
