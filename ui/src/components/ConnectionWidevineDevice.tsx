import { useState } from "react";
import { Button } from "@/components/ui/button";
import {
  portalSetWidevineDevice,
  type PortalConnection,
  type PortalWidevineDevice,
} from "@/lib/api";

/**
 * Asks the account's owner whether Bookclerk may get a Widevine device file
 * from an outside service, and lets them change the answer later. Renders
 * nothing until a download needed the file.
 *
 * @param props - The connection, its store's name, whether the page is busy, a callback while
 *   a save is in flight (so the page holds its refresh), and a callback with
 *   the question after an answer.
 */
export function ConnectionWidevineDevice({
  connection,
  store,
  busy,
  onSavingChange,
  onChanged,
}: {
  connection: PortalConnection;
  store: string;
  busy: boolean;
  onSavingChange: (saving: boolean) => void;
  onChanged: (device: PortalWidevineDevice) => void;
}) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const device = connection.widevine_device;
  if (!device) return null;
  const service = device.service_host ?? "AudibleCdm";

  const serviceHost = device.service_host;

  async function answer(allowed: boolean) {
    setSaving(true);
    onSavingChange(true);
    setError(null);
    try {
      const source = connection.plugin_key || connection.source;
      onChanged(await portalSetWidevineDevice(source, connection.account_id, serviceHost, allowed));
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
      {device.answer === "asked" ? (
        <div className="space-y-2 rounded-lg bg-paper p-3 ring-1 ring-ink/10">
          <p className="font-medium text-ink">
            Some {store} books need a device file. Get one from {service}?
          </p>
          <p>
            {service} is an outside service that {store} doesn&rsquo;t run. Bookclerk would send it
            a token that names your {store} sign-in, and it could read your account details. It
            doesn&rsquo;t get your password and can&rsquo;t make other requests as you.
          </p>
          <p>Until you allow it, those books can&rsquo;t be downloaded.</p>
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
            checked={device.answer === "allowed"}
            disabled={disabled}
            onChange={(event) => void answer(event.target.checked)}
          />
          Get the device file some {store} books need from {service}
        </label>
      )}
      {device.answer === "allowed" ? (
        <p className="text-xs">
          Download a book that failed again. {service} is asked once, when a book first needs the
          file.
        </p>
      ) : null}
      {error ? (
        <p className="text-xs font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
