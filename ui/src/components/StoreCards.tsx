import { useState, type FormEvent, type ReactNode } from "react";
import { Link2, Share2, Unlink } from "lucide-react";
import { ConnectionPace } from "@/components/ConnectionPace";
import { ConnectionPersonalSync } from "@/components/ConnectionPersonalSync";
import { ConnectionScan } from "@/components/ConnectionScan";
import { ConnectionWidevineDevice } from "@/components/ConnectionWidevineDevice";
import { LogoTile } from "@/components/LogoTile";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { PortalBrand, PortalConnection } from "@/lib/api";
import type { ConnectionPatch } from "@/lib/connectionEdits";
import { accountCheckedLine, isSignedOut } from "@/lib/storeAccounts";

/**
 * The columns store cards stand in; they share the width, more of them as it
 * grows, and the cards of a row are as tall as its tallest.
 */
export const STORE_CARD_GRID =
  "grid grid-cols-[repeat(auto-fit,minmax(min(24rem,100%),1fr))] gap-4";

/** A library an account can be added to. */
export interface AddTarget {
  /** Its id. */
  id: string;
  /** Its host name, for the button. */
  name: string;
}

/**
 * One of the reader's store accounts: the store in its own colours, when it
 * was last read, what Bookclerk does with it, and ways to disconnect it.
 *
 * @param props - The account, its store's name, the libraries it can be
 *   added to, whether the page is busy, and what its controls do.
 *   `onSaving` hears of each save as it starts and ends, so the page holds
 *   its refresh; `onChanged` gets each stored setting.
 */
export function StoreAccountCard({
  connection,
  name,
  libraries,
  busy,
  onAddTo,
  onRevoke,
  onRevokeEverywhere,
  onSaving,
  onChanged,
}: {
  connection: PortalConnection;
  name: string;
  libraries: readonly AddTarget[];
  busy: boolean;
  onAddTo: (libraryId: string) => void;
  onRevoke: () => void;
  onRevokeEverywhere: () => void;
  onSaving: (saving: boolean) => void;
  onChanged: (patch: ConnectionPatch) => void;
}) {
  const { brand } = connection;
  const account = connection.label || connection.account_id;
  const signedOut = isSignedOut(connection);
  return (
    <li className="flex flex-col overflow-hidden rounded-xl bg-card ring-1 ring-ink/10">
      <div
        className="flex items-center gap-3.5 bg-ink px-5 py-3.5 text-paper dark:bg-fold dark:text-ink"
        style={{ background: brand?.bg || undefined, color: brand?.fg || undefined }}
      >
        <LogoTile sources={[brand?.logo]} name={name} className="h-12 w-12" />
        <div className="min-w-0">
          <h3 className="font-display text-lg font-semibold">{name}</h3>
          <p className="truncate text-sm" title={account}>
            {account}
          </p>
        </div>
      </div>
      <div className="flex flex-1 flex-col gap-4 px-5 py-4">
        <p className="text-sm text-ink/70">
          {signedOut
            ? "Signed out. Connect the store again to go on."
            : accountCheckedLine(connection.scan)}
          {connection.source_enabled ? "" : " This store isn't turned on here."}
        </p>
        <ConnectionWidevineDevice
          connection={connection}
          store={name}
          busy={busy}
          onSavingChange={onSaving}
          onChanged={(widevine_device) => onChanged({ widevine_device })}
        />
        {signedOut ? null : (
          <ConnectionScan
            connection={connection}
            store={name}
            busy={busy}
            onSavingChange={onSaving}
            onChanged={(scan) => onChanged({ scan })}
          />
        )}
        <ConnectionPersonalSync
          connection={connection}
          store={name}
          busy={busy}
          onChanged={(personal_sync) => onChanged({ personal_sync })}
        />
        <ConnectionPace
          connection={connection}
          busy={busy}
          onSavingChange={onSaving}
          onChanged={(pace) => onChanged({ pace })}
        />
        {/* Every listed connection is still linked, so Revoke stays
            available: a revoke whose cleanup failed leaves the account
            marked revoked but linked, and retrying it finishes the
            cleanup. */}
        <div className="mt-auto flex flex-wrap items-center gap-2 border-t border-ink/10 pt-4">
          {libraries.map((library) => (
            <Button
              key={library.id}
              variant="secondary"
              disabled={busy}
              onClick={() => onAddTo(library.id)}
            >
              <Share2 className="h-4 w-4" />
              Add to {library.name}
            </Button>
          ))}
          <Button
            variant="ghost"
            className={libraries.length > 0 ? undefined : "-ml-3"}
            disabled={busy}
            onClick={onRevoke}
          >
            <Unlink className="h-4 w-4" />
            {libraries.length > 0 ? "Revoke here" : "Revoke"}
          </Button>
          {libraries.length > 0 ? (
            <Button variant="ghost" disabled={busy} onClick={onRevokeEverywhere}>
              <Unlink className="h-4 w-4" />
              Revoke everywhere
            </Button>
          ) : null}
        </div>
      </div>
    </li>
  );
}

/**
 * A store an account can be connected at. A store with a sign-in page of its
 * own opens it; the others take the account's email and password here, in a
 * form that opens on Connect so a browser fills in no password unasked.
 *
 * @param props - The store's name, colours and way to sign in; `disabled`
 *   while nothing can be connected; what Connect and the form do
 *   (`onPassword` answers whether the account was connected); and
 *   `children` for what the store's accounts or its open sign-in say.
 */
export function AddStoreCard({
  name,
  brand,
  auth,
  disabled,
  onBrowserSignIn,
  onPassword,
  children,
}: {
  name: string;
  brand?: PortalBrand | null;
  auth: "browser" | "password";
  disabled: boolean;
  onBrowserSignIn: () => void;
  onPassword: (credentials: { email: string; password: string }) => Promise<boolean>;
  children?: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");

  async function submit(event: FormEvent) {
    event.preventDefault();
    const connected = await onPassword({ email: email.trim(), password });
    setPassword("");
    if (connected) {
      setEmail("");
      setOpen(false);
    }
  }

  return (
    <li
      className="space-y-3 rounded-xl border-t-4 border-ink/25 bg-card px-5 py-4 ring-1 ring-ink/10"
      style={{ borderTopColor: brand?.accent || undefined }}
    >
      <div className="flex items-center gap-3.5">
        <LogoTile sources={[brand?.logo]} name={name} brand={brand} className="h-10 w-10" />
        <h3 className="min-w-0 flex-1 font-display text-lg font-semibold text-ink">{name}</h3>
        <Button
          variant="secondary"
          disabled={disabled}
          aria-label={`Connect ${name}`}
          aria-expanded={auth === "password" ? open : undefined}
          onClick={() => (auth === "browser" ? onBrowserSignIn() : setOpen((shown) => !shown))}
        >
          <Link2 className="h-4 w-4" />
          Connect
        </Button>
      </div>
      {children}
      {open && auth === "password" ? (
        <form className="grid gap-2" onSubmit={(event) => void submit(event)}>
          <Input
            type="email"
            placeholder="Email"
            aria-label={`${name} email`}
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            autoComplete="off"
            required
          />
          <Input
            type="password"
            placeholder="Password"
            aria-label={`${name} password`}
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            autoComplete="off"
            required
          />
          <Button type="submit" className="justify-self-start" disabled={disabled}>
            Save login
          </Button>
        </form>
      ) : (
        <p className="text-sm text-ink/70">
          {auth === "browser"
            ? "You sign in on the store's own page, then come back here."
            : "You sign in here with the email and password you use at the store."}
        </p>
      )}
    </li>
  );
}
