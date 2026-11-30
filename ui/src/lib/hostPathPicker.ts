/**
 * The desktop window's native file and folder picker, for pointing a
 * plugin's requested host file elsewhere on the consent form.
 *
 * Only the desktop window can pick: its host runs on the same computer, so
 * the path the system dialog answers is a path the host can read. A browser
 * never learns a picked file's path, and a remote host could not read it
 * anyway, so elsewhere the form takes a typed path instead.
 */

import { isDesktopWindow } from "@/lib/desktop";
import { tauriBridge, type TauriBridge } from "@/lib/desktopLive";

/** The shell command that opens the system's picker. */
export const PICK_HOST_PATH_COMMAND = "pick_host_path";

/** What the picker selects. */
export type HostPathKind = "file" | "folder";

/**
 * The bridge to pick with, when this page can.
 *
 * @returns The bridge in the desktop window, otherwise `null`.
 */
export function hostPathPicker(): TauriBridge | null {
  return isDesktopWindow() ? tauriBridge() : null;
}

/**
 * Opens the system's picker and answers the chosen absolute path.
 *
 * @param bridge - The desktop window's bridge.
 * @param kind - Whether to choose a file or a folder.
 * @returns The path, or `null` when the person closed the dialog.
 */
export async function pickHostPath(
  bridge: TauriBridge,
  kind: HostPathKind,
): Promise<string | null> {
  const picked = await bridge.invoke(PICK_HOST_PATH_COMMAND, { kind });
  return typeof picked === "string" && picked !== "" ? picked : null;
}
