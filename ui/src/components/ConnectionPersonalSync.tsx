import { useState } from "react";
import { storeLabel } from "@/lib/catalogTitle";
import {
  portalSetPersonalSync,
  type PersonalSyncField,
  type PortalConnection,
  type PortalPersonalSync,
} from "@/lib/api";

/** Plain names of the synced fields, in the order the line lists them. */
const FIELD_NAMES: Record<PersonalSyncField, string> = {
  position: "where you stopped listening",
  finished: "finished books",
  ratings: "ratings",
  review: "reviews",
};

/**
 * The words for a list of fields: "a, b and c".
 *
 * @param fields - The fields.
 * @returns The joined names.
 */
function syncedFieldsLine(fields: PersonalSyncField[]): string {
  const names = (Object.keys(FIELD_NAMES) as PersonalSyncField[])
    .filter((field) => fields.includes(field))
    .map((field) => FIELD_NAMES[field]);
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/**
 * The switch under a store connection that syncs the patron's own listening
 * position, finished books, ratings and reviews with the store. Renders
 * nothing for a store that syncs none.
 *
 * @param props - The connection, whether the page is busy, and a callback
 *   with the stored sync after a change.
 */
export function ConnectionPersonalSync({
  connection,
  busy,
  onChanged,
}: {
  connection: PortalConnection;
  busy: boolean;
  onChanged: (sync: PortalPersonalSync) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const sync = connection.personal_sync;
  if (!sync) return null;
  const store = storeLabel(connection.source);
  const fields = Array.from(new Set([...sync.reads, ...sync.writes]));

  async function toggle(enabled: boolean) {
    setSaving(true);
    setError(null);
    try {
      onChanged(
        await portalSetPersonalSync(
          connection.plugin_key || connection.source,
          connection.account_id,
          enabled,
        ),
      );
    } catch (e) {
      setError(e instanceof Error ? e.message : "Could not save");
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="basis-full space-y-1 text-sm text-ink/70">
      <label className="flex items-center gap-2">
        <input
          type="checkbox"
          checked={sync.enabled}
          disabled={busy || saving}
          onChange={(e) => void toggle(e.target.checked)}
        />
        Keep {syncedFieldsLine(fields)} in step with {store}
      </label>
      {sync.writes.includes("review") ? (
        <p className="text-xs">
          A review goes to {store} only when you tick “Also post on {store}” on it.
        </p>
      ) : null}
      {sync.last_error ? (
        <p className="text-xs text-brick-text">Last sync failed: {sync.last_error}</p>
      ) : null}
      {error ? <p className="text-xs text-brick-text">{error}</p> : null}
    </div>
  );
}
