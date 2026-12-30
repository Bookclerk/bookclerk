import { useCallback, useState } from "react";
import { Group, SwitchRow } from "@/components/settings/rows";
import {
  getMyEngagement,
  isApiError,
  putMyEngagement,
  type EngagementConsent,
  type MyEngagement,
} from "@/lib/api";
import { useLoad } from "@/lib/hooks";

/**
 * Settings, Your account, What suggestions led to: whether the library may
 * remember the books this person opened from its messages and shelves. All
 * of it is off until they turn it on, and none of it changes which messages
 * they get. Shows nothing where the library records nothing.
 */
export function EngagementGroup() {
  const [mine, setMine] = useState<MyEngagement | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      setMine(await getMyEngagement());
    } catch (err) {
      setError(isApiError(err) ? err.message : "These choices could not be read.");
    }
  }, []);
  useLoad(read);

  async function change(part: Partial<EngagementConsent>) {
    if (!mine) return;
    setSaving(true);
    setError(null);
    try {
      const { visits, taste, opens } = { ...mine, ...part };
      setMine(await putMyEngagement({ visits, taste: taste && visits, opens }));
    } catch (err) {
      setError(isApiError(err) ? err.message : "The choice could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  // A choice that is on stays in reach after the library turns its part off.
  const visits = mine && (mine.visits_offered || mine.visits);
  const opens = mine && (mine.opens_offered || mine.opens);
  if (!visits && !opens && !error) return null;
  return (
    <Group
      title="What suggestions led to"
      sub="Off unless you turn it on. It never changes which messages you get, and nothing leaves this library."
    >
      {visits ? (
        <>
          <SwitchRow
            label="Remember books I open from suggestions"
            sub="From emails and from Discover, for 90 days, and whether you then wished for, got or listened to them. Turning it off deletes what was kept. Administrators see totals only"
            checked={mine.visits}
            disabled={saving}
            onChange={(on) => void change({ visits: on })}
          />
          <SwitchRow
            label="Let them count a little toward my taste"
            sub="Much less than a wish or a listen. A suggestion you pass over never counts against anything"
            checked={mine.taste}
            disabled={saving || !mine.visits}
            onChange={(on) => void change({ taste: on })}
          />
        </>
      ) : null}
      {opens ? (
        <SwitchRow
          label="Count opened emails"
          sub="Adds an invisible picture to book emails, counted for everyone together. It does not say who you are and never counts toward your taste"
          checked={mine.opens}
          disabled={saving}
          onChange={(on) => void change({ opens: on })}
        />
      ) : null}
      {error ? (
        <p role="alert" className="py-3 font-semibold text-brick-text">
          {error}
        </p>
      ) : null}
    </Group>
  );
}
