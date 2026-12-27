import { useState } from "react";
import { portalSetConnectionScan, type PortalConnection, type PortalScan } from "@/lib/api";

/**
 * The switch that has Bookclerk look for new books on a store account by
 * itself.
 *
 * @param props - The connection, its store's name, whether the page is busy, a callback while
 *   a save is in flight (so the page holds its refresh), and a callback with
 *   the account's checks after a change.
 */
export function ConnectionScan({
  connection,
  store,
  busy,
  onSavingChange,
  onChanged,
}: {
  connection: PortalConnection;
  store: string;
  busy: boolean;
  onSavingChange: (saving: boolean) => void;
  onChanged: (scan: PortalScan) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function toggle(enabled: boolean) {
    setSaving(true);
    onSavingChange(true);
    setError(null);
    try {
      const source = connection.plugin_key || connection.source;
      onChanged(await portalSetConnectionScan(source, connection.account_id, enabled));
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save");
    } finally {
      setSaving(false);
      onSavingChange(false);
    }
  }

  return (
    <div className="space-y-1 text-sm text-ink/70">
      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1 shrink-0 accent-teal"
          checked={connection.scan.enabled}
          disabled={busy || saving}
          onChange={(event) => void toggle(event.target.checked)}
        />
        Check this account for new books
      </label>
      {connection.personal_sync?.enabled ? (
        <p className="text-xs">Each check also brings back what you changed at {store}.</p>
      ) : null}
      {error ? (
        <p className="text-xs font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
