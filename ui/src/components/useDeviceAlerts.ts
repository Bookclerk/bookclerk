import { useEffect, useMemo, useState } from "react";
import { isDesktopWindow } from "@/lib/desktop";
import { tauriBridge } from "@/lib/desktopLive";
import {
  ALERTS_STORAGE_KEY,
  alertState,
  browserPermission,
  showFirstAlert,
  storeAlerts,
  storedAlerts,
  type AlertSink,
  type AlertState,
} from "@/lib/notifications";

/** Sent on `window` when this tab changes the choice; `storage` covers other tabs. */
const ALERTS_CHANGED = "bookclerk:alerts-changed";

/**
 * Where this page's alerts go: the desktop shell, the browser, or nowhere.
 *
 * @returns The sink.
 */
function pageSink(): AlertSink {
  const bridge = isDesktopWindow() ? tauriBridge() : null;
  if (bridge) return { kind: "desktop", bridge };
  if (browserPermission() !== null) return { kind: "browser" };
  return { kind: "none" };
}

/** This device's alerts and the calls that change them. */
export interface DeviceAlerts {
  /** Where alerts go. */
  sink: AlertSink;
  /** Whether they are on, off, blocked or unavailable. */
  state: AlertState;
  /**
   * Turns them on, asking the browser first when it needs asking, and shows
   * one that says so.
   */
  turnOn: () => Promise<void>;
  /** Turns them off here. */
  turnOff: () => void;
}

/**
 * Whether this device shows notifications outside the app, kept the same
 * everywhere it is shown: the bell, Settings, and other tabs.
 *
 * @returns The state and its switches.
 */
export function useDeviceAlerts(): DeviceAlerts {
  const sink = useMemo(() => pageSink(), []);
  const [state, setState] = useState<AlertState>(() =>
    alertState({ sink, permission: browserPermission, stored: storedAlerts }),
  );

  useEffect(() => {
    const read = () =>
      setState(alertState({ sink, permission: browserPermission, stored: storedAlerts }));
    const onStorage = (e: StorageEvent) => {
      if (e.key === ALERTS_STORAGE_KEY || e.key === null) read();
    };
    const onChanged = (e: Event) => {
      if (e instanceof CustomEvent) setState(e.detail as AlertState);
    };
    window.addEventListener("storage", onStorage);
    window.addEventListener(ALERTS_CHANGED, onChanged);
    return () => {
      window.removeEventListener("storage", onStorage);
      window.removeEventListener(ALERTS_CHANGED, onChanged);
    };
  }, [sink]);

  // Told to every user of the hook, so a private window that refuses
  // storage still shows one answer.
  const announce = (next: AlertState) =>
    window.dispatchEvent(new CustomEvent<AlertState>(ALERTS_CHANGED, { detail: next }));

  async function turnOn() {
    if (sink.kind === "browser") {
      const permission = await Notification.requestPermission().catch(() => "default" as const);
      if (permission !== "granted") {
        announce(permission === "denied" ? "blocked" : "off");
        return;
      }
    }
    if (!(await showFirstAlert(sink))) {
      announce("unsupported");
      return;
    }
    storeAlerts(true);
    announce("on");
  }

  function turnOff() {
    storeAlerts(false);
    announce(alertState({ sink, permission: browserPermission, stored: () => false }));
  }

  return { sink, state, turnOn, turnOff };
}
