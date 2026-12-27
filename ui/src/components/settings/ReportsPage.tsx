import { DiagnosticsReportsList } from "@/components/DiagnosticsSettings";
import { Group, SwitchRow } from "@/components/settings/rows";
import { ServerPageFrame } from "@/components/settings/ServerPageFrame";
import type { ServerSettings } from "@/components/settings/useServerSettings";

/**
 * Settings, Problem reports: what the server tells the people who make
 * Bookclerk, and the reports it sent.
 *
 * @param props - The server's settings.
 */
export function ReportsPage({ server }: { server: ServerSettings }) {
  return (
    <ServerPageFrame
      title="Problem reports"
      sub="What this library tells the people who make Bookclerk. Both start off."
      server={server}
    >
      {({ settings }) => (
        <>
          <Group label="What is shared">
            <SwitchRow
              label="Send a report after a crash or many errors"
              sub="Recent log lines, with secrets, titles and paths taken out first. Each report gets an ID you can look up below"
              checked={settings["diagnostics.share_reports"] === "true"}
              disabled={server.busy}
              onChange={(on) => void server.save({ "diagnostics.share_reports": String(on) })}
            />
            <SwitchRow
              label="Count this library"
              sub="Once a week: a random number, the version and the system. Reports carry the number too, to show how many libraries a problem affects. Nothing about your library or accounts"
              checked={settings["diagnostics.share_usage"] === "true"}
              disabled={server.busy}
              onChange={(on) => void server.save({ "diagnostics.share_usage": String(on) })}
            />
          </Group>
          <DiagnosticsReportsList />
        </>
      )}
    </ServerPageFrame>
  );
}
