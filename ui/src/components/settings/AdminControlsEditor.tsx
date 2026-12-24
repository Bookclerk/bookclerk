import { useCallback, useState } from "react";
import {
  getDefaultAdminControls,
  getUserAdminControls,
  isApiError,
  patchDefaultAdminControls,
  patchUserAdminControls,
  type AdminControl,
  type AdminControlOverrides,
  type AdminControls,
} from "@/lib/api";
import {
  ADMIN_CONTROLS,
  ALL_ADMIN_ALLOWED,
  adminOverrideChoice,
  type AdminOverrideChoice,
} from "@/lib/adminControls";
import { useKeyChanged, useLoad } from "@/lib/hooks";
import { ControlRows } from "@/components/settings/ControlRows";
import { Group } from "@/components/settings/rows";

/** Whose switches the editor changes. */
export type AdminControlsTarget = { kind: "user"; userId: number } | { kind: "default" };

/** Props of {@link AdminControlsEditor}. */
export interface AdminControlsEditorProps {
  /** One Administrator, or the library's default. */
  target: AdminControlsTarget;
  /** True while the person may not change them. */
  disabled?: boolean;
}

/**
 * Edits what Administrators may do; only an Owner or the operator sees it.
 * For the library's default each is a switch; for one
 * Administrator each switch follows the default or is set on or off for
 * them alone. Every change saves at once.
 */
export function AdminControlsEditor({ target, disabled = false }: AdminControlsEditorProps) {
  const [loaded, setLoaded] = useState(false);
  const [defaults, setDefaults] = useState<AdminControls>(ALL_ADMIN_ALLOWED);
  const [overrides, setOverrides] = useState<AdminControlOverrides>({});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const userId = target.kind === "user" ? target.userId : null;

  // Another user's switches: hide the last ones until these are read.
  const userIdChanged = useKeyChanged(userId);
  if (userIdChanged) {
    setLoaded(false);
    setError(null);
  }

  const read = useCallback(async () => {
    try {
      if (userId === null) {
        setDefaults((await getDefaultAdminControls()).controls);
      } else {
        const res = await getUserAdminControls(userId);
        setDefaults(res.defaults);
        setOverrides(res.overrides);
      }
      setLoaded(true);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The switches could not be read.");
    }
  }, [userId]);

  useLoad(read);

  async function saveDefault(control: AdminControl, value: boolean) {
    setSaving(true);
    setError(null);
    try {
      setDefaults((await patchDefaultAdminControls({ [control]: value })).controls);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The switches could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  async function saveOverride(id: number, control: AdminControl, choice: AdminOverrideChoice) {
    setSaving(true);
    setError(null);
    try {
      const res = await patchUserAdminControls(id, { [control]: choice });
      setDefaults(res.defaults);
      setOverrides(res.overrides);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The switches could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  const locked = disabled || saving || !loaded;

  return (
    <Group
      title={userId === null ? "Administrators" : "What they can do as an administrator"}
      sub={
        userId === null
          ? "Administrators follow these unless you change one of them alone. Only an Owner can change them."
          : "Only an Owner can change these."
      }
    >
      <ControlRows
        controls={ADMIN_CONTROLS}
        defaults={defaults}
        disabled={locked}
        patron={
          userId === null
            ? undefined
            : {
                choice: (control) => adminOverrideChoice(overrides, control),
                followLabel: (allowed) => `Same as administrators: ${allowed ? "Yes" : "No"}`,
                onChoose: (control, choice) => void saveOverride(userId, control, choice),
              }
        }
        onDefault={(control, allowed) => void saveDefault(control, allowed)}
      />
      {error ? (
        <p role="alert" className="py-3 font-semibold text-brick-text">
          {error}
        </p>
      ) : null}
    </Group>
  );
}
