import { afterEach, describe, expect, it, vi } from "vitest";
import { OPEN_IN_BROWSER_COMMAND, openInBrowser } from "./openInBrowser";

/**
 * Stands `window` in for a page at `origin`.
 *
 * @param origin - The page's origin.
 * @param invoke - The desktop shell's commands, when there is a shell.
 * @returns The stand-in for `window.open`.
 */
function page(origin: string, invoke?: (command: string, args: unknown) => Promise<unknown>) {
  const open = vi.fn();
  const [protocol, host] = origin.split("//");
  vi.stubGlobal("window", {
    location: { protocol, host },
    open,
    ...(invoke && {
      __TAURI_INTERNALS__: {
        invoke,
        transformCallback: () => 1,
        unregisterCallback: () => undefined,
      },
    }),
  });
  return open;
}

afterEach(() => vi.unstubAllGlobals());

const URL = "https://books.example.com/api/portal/sign-in/x";

describe("openInBrowser", () => {
  it("opens a tab in a browser", async () => {
    const open = page("https://books.example.com");
    await openInBrowser(URL);
    expect(open).toHaveBeenCalledWith(URL, "_blank", "noopener");
  });

  it("asks the shell in the desktop window", async () => {
    const invoke = vi.fn(() => Promise.resolve(null));
    const open = page("bookclerk://localhost", invoke);
    await openInBrowser(URL);
    expect(invoke).toHaveBeenCalledWith(OPEN_IN_BROWSER_COMMAND, { url: URL });
    expect(open).not.toHaveBeenCalled();
  });

  it("passes on what the shell refused", async () => {
    page("bookclerk://localhost", () => Promise.reject("no browser was found"));
    await expect(openInBrowser(URL)).rejects.toThrow("no browser was found");
  });
});
