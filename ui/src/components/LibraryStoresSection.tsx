import { useEffect, useRef, useState, type FormEvent } from "react";
import { ExternalLink, Link2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { ClerkCardView } from "@/lib/clerk";
import {
  asSignInRead,
  clerkStoresFailure,
  connectClerkStorePassword,
  fetchClerkStores,
  startClerkStoreSignIn,
  type ClerkStore,
  type ClerkStores,
} from "@/lib/clerkStores";
import { isDesktopWindow } from "@/lib/desktop";
import { useLatest } from "@/lib/hooks";
import { openInBrowser } from "@/lib/openInBrowser";
import { activeConnections, connectedLine, signInEnded, type StoreSignIn } from "@/lib/storeSignIn";

/** How long the library keeps an unopened sign-in page, less a margin, in milliseconds. */
const PAGE_WAITS_MS = 110_000;

/** What {@link LibraryStoresSection} follows. */
export interface LibraryStoresSectionProps {
  /** The library's card. */
  card: ClerkCardView;
  /** Reads the library again whenever it changes: the page's own reads. */
  round: number;
}

/** How often the library is asked while a browser sign-in is open, in milliseconds. */
const SIGN_IN_POLL_MS = 4_000;

/** What {@link LibraryStoresView} shows and does. */
export interface LibraryStoresViewProps {
  /** The library's name. */
  library: string;
  /** Its stores and the person's accounts; `null` until the first read answers. */
  stores: ClerkStores | null;
  /** What went wrong, if anything. */
  error: string | null;
  /** What to tell the person about the last sign-in. */
  notice: string | null;
  /** Whether a request is under way. */
  busy: boolean;
  /** The store whose browser sign-in this page started, until it ends. */
  signingIn: string | null;
  /** Starts a browser sign-in. */
  onConnect: (store: ClerkStore) => void;
  /** Signs in with a password; answers whether the account was connected. */
  onPassword: (
    store: ClerkStore,
    credentials: { email: string; password: string },
  ) => Promise<boolean>;
  /**
   * Opens the page of the sign-in under way, for a browser that blocked it;
   * `null` when it cannot be opened again.
   */
  onReopen: (() => void) | null;
  /** Opens the library's own Accounts page. */
  onManage: () => void;
}

/** A browser sign-in this section started, with its page. */
interface OpenedSignIn extends StoreSignIn {
  /**
   * The one-use page of the sign-in, on the library, while it may not have
   * been opened; `null` afterwards.
   */
  url: string | null;
}

/**
 * One library's stores as a clerk shows them: connect an account, see the
 * accounts connected there, and a way to the library's own page for the rest.
 *
 * @param props - The state to show and what its buttons do.
 */
export function LibraryStoresView({
  library,
  stores,
  error,
  notice,
  busy,
  signingIn,
  onConnect,
  onPassword,
  onReopen,
  onManage,
}: LibraryStoresViewProps) {
  const [open, setOpen] = useState<string | null>(null);
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");

  async function submit(event: FormEvent, store: ClerkStore) {
    event.preventDefault();
    const connected = await onPassword(store, { email: email.trim(), password });
    setPassword("");
    if (connected) {
      setEmail("");
      setOpen(null);
    }
  }

  return (
    <section className="space-y-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-lg font-semibold text-ink">Stores on {library}</h2>
        <Button variant="ghost" onClick={onManage}>
          <ExternalLink className="h-4 w-4" />
          Manage on {library}
        </Button>
      </div>
      <p className="text-sm text-ink/70">
        The library keeps these accounts and gets your books from them.
      </p>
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
      {stores === null ? (
        error ? null : (
          <p className="text-sm text-ink/70" role="status" aria-busy="true">
            Asking the library…
          </p>
        )
      ) : stores.stores.length === 0 ? (
        <p className="text-sm text-ink/70">This library has no stores to connect.</p>
      ) : (
        <>
          {stores.may_connect ? null : (
            <p className="text-sm text-ink/70">
              The library&apos;s administrator hasn&apos;t allowed you to connect store accounts.
            </p>
          )}
          <ul className="divide-y divide-ink/10 bg-card">
            {stores.stores.map((store) => {
              const accounts = stores.accounts.filter((account) => account.store === store.id);
              return (
                <li key={store.id} className="px-3 py-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <p className="font-medium text-ink">{store.name}</p>
                      {accounts.length === 0 ? (
                        <p className="text-xs text-ink/70">Not connected</p>
                      ) : (
                        accounts.map((account) => (
                          <p key={account.account_id} className="text-xs text-ink/70">
                            {account.label || account.account_id}
                            {account.active ? "" : " · signed out, connect it again"}
                          </p>
                        ))
                      )}
                    </div>
                    <Button
                      variant="secondary"
                      disabled={busy || !stores.may_connect}
                      aria-label={`Connect ${store.name}`}
                      onClick={() => {
                        if (store.auth === "browser") onConnect(store);
                        else setOpen(open === store.id ? null : store.id);
                      }}
                    >
                      <Link2 className="h-4 w-4" />
                      Connect
                    </Button>
                  </div>
                  {open === store.id && store.auth === "password" ? (
                    <form
                      className="mt-3 grid gap-2 sm:grid-cols-[1fr_1fr_auto]"
                      onSubmit={(event) => void submit(event, store)}
                    >
                      <Input
                        type="email"
                        placeholder="Email"
                        aria-label={`${store.name} email`}
                        value={email}
                        onChange={(event) => setEmail(event.target.value)}
                        autoComplete="off"
                        required
                      />
                      <Input
                        type="password"
                        placeholder="Password"
                        aria-label={`${store.name} password`}
                        value={password}
                        onChange={(event) => setPassword(event.target.value)}
                        autoComplete="off"
                        required
                      />
                      <Button type="submit" disabled={busy}>
                        Save login
                      </Button>
                    </form>
                  ) : null}
                  {signingIn === store.id ? (
                    <p className="mt-2 text-sm text-ink/70" role="status">
                      Finish signing in to {store.name} in your browser and this page updates by
                      itself.{" "}
                      {onReopen ? (
                        <>
                          If no page opened,{" "}
                          <button
                            type="button"
                            className="font-medium text-ink underline underline-offset-2"
                            onClick={onReopen}
                          >
                            open it now
                          </button>
                          .
                        </>
                      ) : (
                        "To start again, choose Connect."
                      )}
                    </p>
                  ) : null}
                </li>
              );
            })}
          </ul>
        </>
      )}
    </section>
  );
}

/**
 * The stores of one library this install holds a card for, on a clerk's
 * Accounts page.
 *
 * The library is read with the page, after each change, and every
 * few seconds while a browser sign-in this page started is open.
 *
 * @param props - The library's card and the page's round of reads.
 */
export function LibraryStoresSection({ card, round }: LibraryStoresSectionProps) {
  const [stores, setStores] = useState<ClerkStores | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [signIn, setSignIn] = useState<OpenedSignIn | null>(null);
  // Reads, numbered as they start: an answer older than the one shown is dropped.
  const reads = useRef({ started: 0, shown: 0 });

  /** Reads the library and shows the answer unless a newer one is up. */
  async function read(): Promise<ClerkStores> {
    reads.current.started += 1;
    const seq = reads.current.started;
    const list = await fetchClerkStores(card.library_id);
    if (seq >= reads.current.shown) {
      reads.current.shown = seq;
      setStores(list);
      const ended = signIn && signInEnded(signIn, asSignInRead(list), seq);
      if (ended) {
        setSignIn((current) => (current === signIn ? null : current));
        setNotice(ended);
      }
    }
    return list;
  }
  const latestRead = useLatest(read);

  useEffect(() => {
    latestRead.current().then(
      () => setError(null),
      (err: unknown) => setError(clerkStoresFailure(err)),
    );
  }, [card.library_id, round, latestRead]);

  const unopened = signIn?.url ?? null;
  useEffect(() => {
    if (unopened === null) return;
    const timer = setTimeout(() => forget(unopened), PAGE_WAITS_MS);
    return () => clearTimeout(timer);
  }, [unopened]);

  const waiting = signIn !== null;
  useEffect(() => {
    if (!waiting) return;
    // A failed read keeps what is shown; the next one tries again.
    const timer = setInterval(
      () => void latestRead.current().catch(() => undefined),
      SIGN_IN_POLL_MS,
    );
    return () => clearInterval(timer);
  }, [waiting, latestRead]);

  /** Stops offering a page that was opened, or waited too long. */
  function forget(url: string) {
    setSignIn((current) => (current?.url === url ? { ...current, url: null } : current));
  }

  /** Opens the page again from the person's own click, which no browser blocks. */
  function reopen(url: string) {
    forget(url);
    void openInBrowser(url);
  }

  /** Runs one action with the page's messages cleared; answers whether it worked. */
  async function act(action: () => Promise<void>): Promise<boolean> {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await action();
      return true;
    } catch (err) {
      setError(clerkStoresFailure(err));
      return false;
    } finally {
      setBusy(false);
    }
  }

  return (
    <LibraryStoresView
      library={card.library_name}
      stores={stores}
      error={error}
      notice={notice}
      busy={busy}
      signingIn={signIn?.sourceId ?? null}
      onConnect={(store) =>
        void act(async () => {
          setSignIn(null);
          // The accounts as they are now, to tell a new one by.
          const list = await read();
          const url = await startClerkStoreSignIn(card.library_id, store.id);
          setSignIn({
            sourceId: store.id,
            name: store.name,
            before: activeConnections(asSignInRead(list).connections, store.id),
            startedAt: reads.current.started,
            // Only a browser tab can block the page; the app's shell says so.
            url: isDesktopWindow() ? null : url,
          });
          await openInBrowser(url);
        })
      }
      onPassword={(store, credentials) =>
        act(async () => {
          await connectClerkStorePassword(card.library_id, store.id, credentials);
          setNotice(connectedLine(store.name));
          await read();
        })
      }
      onReopen={unopened === null ? null : () => reopen(unopened)}
      onManage={() => void act(() => openInBrowser(`${card.origin}/accounts`))}
    />
  );
}
