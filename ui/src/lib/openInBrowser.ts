/**
 * Opening a page in the system browser.
 *
 * In a browser that is a new tab. The desktop window has none: it shows
 * only the app's own pages, so its shell hands the address to the system's
 * default browser (`open_in_browser`, which takes only `https` addresses
 * and loopback `http` ones).
 */

import { isDesktopWindow } from "@/lib/desktop";
import { tauriBridge } from "@/lib/desktopLive";

/** The shell command that opens an address in the system browser. */
export const OPEN_IN_BROWSER_COMMAND = "open_in_browser";

/**
 * Opens `url` in the system browser.
 *
 * @param url - The absolute address of the page.
 * @throws When the desktop window's shell refused the address or found no
 *   browser.
 */
export async function openInBrowser(url: string): Promise<void> {
  const bridge = isDesktopWindow() ? tauriBridge() : null;
  if (!bridge) {
    window.open(url, "_blank", "noopener");
    return;
  }
  try {
    await bridge.invoke(OPEN_IN_BROWSER_COMMAND, { url });
  } catch (err) {
    // Tauri rejects with the command's error text itself.
    throw new Error(typeof err === "string" ? err : "The browser could not be opened.");
  }
}
