import { useCallback, useState } from "react";
import { Group, PageMessages, Row, SettingsTitle, SwitchRow } from "@/components/settings/rows";
import {
  getEngagementReport,
  getEngagementSettings,
  isApiError,
  putEngagementSettings,
  type EngagementRun,
  type EngagementSettings,
} from "@/lib/api";
import { campaignName, runWeek } from "@/lib/engagement";
import { useLoad } from "@/lib/hooks";

/** One number of a run, with its name. */
function Count({ name, value }: { name: string; value: number }) {
  return (
    <div className="flex items-baseline justify-between gap-3">
      <dt className="text-ink/70">{name}</dt>
      <dd className="font-semibold tabular-nums text-ink">{value.toLocaleString()}</dd>
    </div>
  );
}

/** One campaign run of the report. */
function RunRow({ run, minPatrons }: { run: EngagementRun; minPatrons: number }) {
  const people = `${run.patrons} ${run.patrons === 1 ? "patron" : "patrons"}`;
  return (
    <Row
      label={campaignName(run.campaign, run.surface)}
      sub={runWeek(run.run)}
      value={run.visits ? `${run.visits.visits.toLocaleString()} opened` : people}
    >
      <dl className="grid gap-x-10 gap-y-1.5 sm:grid-cols-2">
        {run.surface === "email" ? (
          <>
            <Count name="Patrons who share this" value={run.patrons} />
            {run.shown === null ? null : (
              <Count name="Suggestions sent to them" value={run.shown} />
            )}
          </>
        ) : null}
        {run.visits ? (
          <>
            <Count name="Opened in Bookclerk" value={run.visits.visits} />
            <Count name="Wished for afterwards" value={run.visits.wishes} />
            <Count name="Came into the library" value={run.visits.acquisitions} />
            <Count name="Started" value={run.visits.starts} />
            <Count name="Finished" value={run.visits.finishes} />
          </>
        ) : null}
        {run.opens ? (
          <Count
            name={`Emails opened, estimated, of ${run.opens.messages.toLocaleString()}`}
            value={run.opens.estimated}
          />
        ) : null}
      </dl>
      {run.visits ? null : (
        <p className="text-ink/70">
          What they opened shows once at least {minPatrons} patrons who share this are in it, so it
          is never about one person.
        </p>
      )}
    </Row>
  );
}

/**
 * Settings, Book messages: whether the library may record what its
 * suggestions led to, and the totals. Patrons choose for themselves as
 * well, and nobody is named here.
 */
export function MessagesPage() {
  const [settings, setSettings] = useState<EngagementSettings | null>(null);
  const [report, setReport] = useState<{ min_patrons: number; runs: EngagementRun[] } | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      const [nextSettings, nextReport] = await Promise.all([
        getEngagementSettings(),
        getEngagementReport(),
      ]);
      setSettings(nextSettings);
      setReport(nextReport);
    } catch (err) {
      setError(isApiError(err) ? err.message : "This page could not be read.");
    }
  }, []);
  useLoad(read);

  async function change(part: Partial<EngagementSettings>) {
    if (!settings) return;
    const next = { ...settings, ...part };
    setSaving(true);
    setError(null);
    try {
      await putEngagementSettings(next);
      setSettings(next);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The switch could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      <SettingsTitle title="Book messages">
        What patrons do with the books this library suggests, in emails and on Discover.
      </SettingsTitle>
      <PageMessages error={error} />
      {settings ? (
        <Group
          title="What is measured"
          sub="Only for patrons who turn it on under Your account. No outside service is involved, and invitations and sign-in mail are never measured."
        >
          <SwitchRow
            label="Record books opened from suggestions"
            sub="Links in book emails say which email they are from. A visit counts when the patron is signed in and uses the page"
            checked={settings.visits}
            disabled={saving}
            onChange={(on) => void change({ visits: on })}
          />
          <SwitchRow
            label="Estimate opened emails"
            sub="Adds an invisible picture to book emails. Rough at best: many mail apps block it, or load it before anyone reads"
            checked={settings.opens}
            disabled={saving}
            onChange={(on) => void change({ opens: on })}
          />
        </Group>
      ) : null}
      {report ? (
        <Group title="What suggestions led to" sub="Totals by week. They name nobody.">
          {report.runs.length === 0 ? (
            <Row label="Nothing yet" sub="Totals appear once patrons turn this on" />
          ) : (
            report.runs.map((run) => (
              <RunRow
                key={`${run.campaign}:${run.run}:${run.surface}`}
                run={run}
                minPatrons={report.min_patrons}
              />
            ))
          )}
        </Group>
      ) : null}
    </>
  );
}
