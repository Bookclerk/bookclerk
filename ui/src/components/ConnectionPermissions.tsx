import { useState } from "react";
import { Button } from "@/components/ui/button";
import {
  portalSetConnectionPermission,
  type PortalConnection,
  type PortalConnectionPermission,
} from "@/lib/api";

/**
 * Asks the account's owner whether the store's plugin may use each outside
 * service a download needed, and lets them change an answer later. Renders
 * nothing until a download needed one.
 *
 * @param props - The connection, whether the page is busy, a callback while
 *   a save is in flight (so the page holds its refresh), and a callback with
 *   the account's permissions after an answer.
 */
export function ConnectionPermissions({
  connection,
  busy,
  onSavingChange,
  onChanged,
}: {
  connection: PortalConnection;
  busy: boolean;
  onSavingChange: (saving: boolean) => void;
  onChanged: (permissions: PortalConnectionPermission[]) => void;
}) {
  return connection.permissions.map((permission) => (
    <ConnectionPermission
      key={permission.permission}
      connection={connection}
      permission={permission}
      busy={busy}
      onSavingChange={onSavingChange}
      onChanged={(answered) =>
        onChanged(
          connection.permissions.map((one) =>
            one.permission === answered.permission ? answered : one,
          ),
        )
      }
    />
  ));
}

/**
 * One outside service: the question with the plugin's own explanation until
 * the owner answers, then a checkbox that changes the answer.
 *
 * @param props - As {@link ConnectionPermissions}, for one permission.
 */
function ConnectionPermission({
  connection,
  permission,
  busy,
  onSavingChange,
  onChanged,
}: {
  connection: PortalConnection;
  permission: PortalConnectionPermission;
  busy: boolean;
  onSavingChange: (saving: boolean) => void;
  onChanged: (permission: PortalConnectionPermission) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { title, description, service } = permission;

  async function answer(allowed: boolean) {
    setSaving(true);
    onSavingChange(true);
    setError(null);
    try {
      const source = connection.plugin_key || connection.source;
      onChanged(
        await portalSetConnectionPermission(source, connection.account_id, permission, allowed),
      );
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save");
    } finally {
      setSaving(false);
      onSavingChange(false);
    }
  }

  const disabled = busy || saving;
  return (
    <div className="space-y-2 text-sm text-ink/70">
      {permission.answer === "asked" ? (
        <div className="space-y-2 rounded-lg bg-paper p-3 ring-1 ring-ink/10">
          <p className="font-medium break-words text-ink">
            {title}: allow {service}?
          </p>
          <p className="break-words">{description}</p>
          <p>
            {service} is an outside service. Until you allow it, nothing is sent to it, and books
            that need it can&rsquo;t be downloaded.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button disabled={disabled} onClick={() => void answer(true)}>
              Allow
            </Button>
            <Button variant="secondary" disabled={disabled} onClick={() => void answer(false)}>
              Don&rsquo;t allow
            </Button>
          </div>
        </div>
      ) : (
        <label className="flex items-start gap-2">
          <input
            type="checkbox"
            className="mt-1 shrink-0 accent-teal"
            checked={permission.answer === "allowed"}
            disabled={disabled}
            onChange={(event) => void answer(event.target.checked)}
          />
          <span className="min-w-0 break-words">
            {title}: {service}
          </span>
        </label>
      )}
      {permission.answer === "allowed" ? (
        <p className="text-xs">Now download a book that failed again.</p>
      ) : null}
      {error ? (
        <p className="text-xs font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
