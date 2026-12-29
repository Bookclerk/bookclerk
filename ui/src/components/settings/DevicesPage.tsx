import { RefreshCw } from "lucide-react";
import { ConnectedServicesGroup } from "@/components/settings/ConnectedServicesGroup";
import { PlayerAppsGroup } from "@/components/settings/PlayerAppsGroup";
import { Group, Row, SettingsTitle, SwitchRow } from "@/components/settings/rows";
import { SignedInGroup } from "@/components/settings/SignedInGroup";
import { Button } from "@/components/ui/button";
import { useDeviceAlerts } from "@/components/useDeviceAlerts";
import type { ListedSession } from "@/lib/api";

/** The switch for notifications outside the app, on this device only. */
function DeviceAlertsGroup() {
  const { state, turnOn, turnOff } = useDeviceAlerts();
  return (
    <Group title="Notifications on this device">
      {state === "on" || state === "off" ? (
        <SwitchRow
          label="Show alerts"
          sub="When your store's books arrive or something you follow has a new title, while you are not looking at Bookclerk"
          checked={state === "on"}
          onChange={(on) => void (on ? turnOn() : turnOff())}
        />
      ) : (
        <Row
          label="Show alerts"
          sub={
            state === "blocked"
              ? "This browser blocks notifications from this site. Allow them in its site settings."
              : "This browser cannot show notifications."
          }
          value="Off"
        />
      )}
    </Group>
  );
}

/**
 * Settings, Devices and apps: where the person is signed in, the passwords
 * their player apps use, the services linked to them, and this device's
 * notifications.
 *
 * @param props - The sessions as last read with their calls, and whether
 *   the page belongs to a patron acting as themselves (`ownAccount`), who
 *   alone has player apps, connected services and notifications here.
 */
export function DevicesPage({
  ownAccount,
  sessions,
  busy,
  error,
  onRefresh,
  onRevoke,
  onRevokeOthers,
}: {
  ownAccount: boolean;
  sessions: ListedSession[];
  busy: boolean;
  error: string | null;
  onRefresh: () => void;
  onRevoke: (id: number) => void;
  onRevokeOthers: () => void;
}) {
  return (
    <>
      <SettingsTitle
        title="Devices and apps"
        actions={
          <Button type="button" variant="ghost" disabled={busy} onClick={onRefresh}>
            <RefreshCw className="h-4 w-4" aria-hidden />
            Refresh
          </Button>
        }
      >
        Everywhere you are signed in, and the apps that play your books.
      </SettingsTitle>
      <SignedInGroup
        sessions={sessions}
        busy={busy}
        error={error}
        onRevoke={onRevoke}
        onRevokeOthers={onRevokeOthers}
      />
      {ownAccount ? <PlayerAppsGroup /> : null}
      {ownAccount ? <ConnectedServicesGroup /> : null}
      {ownAccount ? <DeviceAlertsGroup /> : null}
    </>
  );
}
