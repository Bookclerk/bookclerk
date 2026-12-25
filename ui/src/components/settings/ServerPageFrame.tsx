import type { ReactNode } from "react";
import { RefreshCw } from "lucide-react";
import { ErrorStatePage } from "@/components/ErrorStatePage";
import { PageMessages, SettingsTitle } from "@/components/settings/rows";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import { Button } from "@/components/ui/button";
import type { SettingsResponse } from "@/lib/api";

/**
 * A page of the server's settings: its title, what happened to the last
 * change, and the page itself once the settings are read.
 *
 * @param props - `children` draws the page from the settings.
 */
export function ServerPageFrame({
  title,
  sub,
  server,
  children,
}: {
  title: string;
  sub: ReactNode;
  server: ServerSettings;
  children: (settings: SettingsResponse) => ReactNode;
}) {
  const { settings, loading, loadError, busy, error, notice, refresh } = server;
  return (
    <>
      <SettingsTitle
        title={title}
        actions={
          <Button
            type="button"
            variant="ghost"
            onClick={() => void refresh()}
            disabled={loading || busy}
          >
            <RefreshCw className="h-4 w-4" aria-hidden />
            Refresh
          </Button>
        }
      >
        {sub}
      </SettingsTitle>
      {error || notice ? <PageMessages error={error} notice={notice} /> : null}
      {settings ? (
        children(settings)
      ) : loading ? (
        <p className="text-ink/70" role="status">
          Loading…
        </p>
      ) : (
        <ErrorStatePage
          title="These settings are unavailable"
          message={
            loadError ??
            "The server's settings could not be read. Check that Bookclerk is running and that you still have operator access."
          }
          onRetry={() => void refresh()}
        />
      )}
    </>
  );
}
