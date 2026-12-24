import { useCallback, useState } from "react";
import {
  getDefaultControls,
  getUserControls,
  isApiError,
  patchDefaultControls,
  patchUserControls,
  type ControlOverrides,
  type MemberControl,
  type MemberControls,
} from "@/lib/api";
import {
  LIBRARY_DEFAULT,
  MEMBER_CONTROLS,
  overrideChoice,
  type OverrideChoice,
} from "@/lib/memberControls";
import { useKeyChanged, useLoad } from "@/lib/hooks";
import { ControlRows } from "@/components/settings/ControlRows";
import { Group } from "@/components/settings/rows";

/** Whose controls the editor changes. */
export type MemberControlsTarget = { kind: "user"; userId: number } | { kind: "default" };

/** Props of {@link MemberControlsEditor}. */
export interface MemberControlsEditorProps {
  /** One patron, or the library's default. */
  target: MemberControlsTarget;
  /** True while the person may not change them. */
  disabled?: boolean;
}

/**
 * Edits what patrons may do. For the library's default each control is a
 * switch; for one patron each control follows the default or is set on
 * or off for them alone. Every change saves at once.
 */
export function MemberControlsEditor({ target, disabled = false }: MemberControlsEditorProps) {
  const [loaded, setLoaded] = useState(false);
  const [defaults, setDefaults] = useState<MemberControls>(LIBRARY_DEFAULT);
  const [overrides, setOverrides] = useState<ControlOverrides>({});
  const [applies, setApplies] = useState(true);
  const [followsDefault, setFollowsDefault] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const userId = target.kind === "user" ? target.userId : null;

  // Another user's controls: hide the last ones until these are read.
  const userIdChanged = useKeyChanged(userId);
  if (userIdChanged) {
    setLoaded(false);
    setError(null);
  }

  const read = useCallback(async () => {
    try {
      if (userId === null) {
        setDefaults((await getDefaultControls()).controls);
      } else {
        const res = await getUserControls(userId);
        setDefaults(res.defaults);
        setOverrides(res.overrides);
        setApplies(res.applies);
        setFollowsDefault(res.follows_default);
      }
      setLoaded(true);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The controls could not be read.");
    }
  }, [userId]);

  useLoad(read);

  async function saveDefault(control: MemberControl, value: boolean) {
    setSaving(true);
    setError(null);
    try {
      // Only this control: another Administrator's change to another
      // control is kept.
      setDefaults((await patchDefaultControls({ [control]: value })).controls);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The controls could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  async function saveOverride(id: number, control: MemberControl, choice: OverrideChoice) {
    setSaving(true);
    setError(null);
    try {
      const res = await patchUserControls(id, { [control]: choice });
      setDefaults(res.defaults);
      setOverrides(res.overrides);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The controls could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  const locked = disabled || saving || !loaded;
  const sub =
    userId === null
      ? "Members follow these unless you change one of them alone."
      : !applies
        ? "Owners may always do everything. What you set here applies if their role changes."
        : !followsDefault
          ? "Administrators don't follow what members can do. Only what is turned off here limits them, and only an Owner can change it."
          : "Where one is set for this patron, the library's choice for members no longer changes it.";

  return (
    <Group title={userId === null ? "Members" : "What they can do"} sub={sub}>
      <ControlRows
        controls={MEMBER_CONTROLS}
        defaults={defaults}
        disabled={locked}
        patron={
          userId === null
            ? undefined
            : {
                choice: (control) => overrideChoice(overrides, control),
                followLabel: (allowed) =>
                  followsDefault ? `Same as members: ${allowed ? "Yes" : "No"}` : "Not set: Yes",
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
