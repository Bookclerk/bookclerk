import { useCallback, useState } from "react";
import { Group, SwitchRow } from "@/components/settings/rows";
import { isApiError } from "@/lib/api";
import { useLoad } from "@/lib/hooks";
import {
  getSharing,
  setSharing,
  sharingSwitches,
  type Sharing,
  type SharingKind,
} from "@/lib/sharing";

/**
 * What patrons see of each other: on What patrons can do, the library's
 * switches; on Your account, the person's own. Every change saves at once.
 * Shows nothing on Your account for someone who has none, and for a server
 * that shares nothing.
 *
 * @param props - `whose` switches these are.
 */
export function SharingGroup({ whose }: { whose: "library" | "me" }) {
  const [sharing, setShared] = useState<Sharing | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      setShared(await getSharing());
    } catch (err) {
      setError(isApiError(err) ? err.message : "What patrons see of each other could not be read.");
    }
  }, []);
  useLoad(read);

  async function change(kind: SharingKind, on: boolean) {
    setSaving(true);
    setError(null);
    try {
      await setSharing(whose, kind, on);
      setShared((current) => {
        const state = current?.[kind];
        return state ? { ...current, [kind]: { ...state, [whose]: on } } : current;
      });
      // Someone else may have changed another switch since these were read.
      await read();
    } catch (err) {
      setError(isApiError(err) ? err.message : "The switch could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  const switches = sharing ? sharingSwitches(sharing, whose) : [];
  if (switches.length === 0 && !error) return null;
  return (
    <Group title={whose === "library" ? "Between patrons" : "What other patrons see"}>
      {switches.map(({ kind, label, detail, on }) => (
        <SwitchRow
          key={kind}
          label={label}
          sub={detail}
          checked={on}
          disabled={saving}
          onChange={(next) => void change(kind, next)}
        />
      ))}
      {error ? (
        <p role="alert" className="py-3 font-semibold text-brick-text">
          {error}
        </p>
      ) : null}
    </Group>
  );
}
