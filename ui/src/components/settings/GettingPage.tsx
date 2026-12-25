import { Group, LinkRow, SwitchRow } from "@/components/settings/rows";
import { ServerPageFrame } from "@/components/settings/ServerPageFrame";
import { TextRow } from "@/components/settings/TextRow";
import type { ServerSettings } from "@/components/settings/useServerSettings";
import { wholeNumberProblem } from "@/lib/serverSettings";

/** The server's own `library.upgrade_daily_limit`. */
const DEFAULT_UPGRADES = "5";

/** The highest `library.upgrade_daily_limit` the server accepts. */
const MAX_UPGRADES = 100;

/**
 * Settings, Getting books: what happens when a store account has something
 * new, and when a store has a better file.
 *
 * @param props - The server's settings; `onOpenAccounts` opens Accounts.
 */
export function GettingPage({
  server,
  onOpenAccounts,
}: {
  server: ServerSettings;
  onOpenAccounts: () => void;
}) {
  return (
    <ServerPageFrame
      title="Getting books"
      sub="What happens when a store account has something new."
      server={server}
    >
      {({ settings }) => {
        const upgrades = settings["library.upgrade_quality"] === "true";
        const limit = settings["library.upgrade_daily_limit"] ?? DEFAULT_UPGRADES;
        return (
          <>
            <Group label="New and better files">
              <SwitchRow
                label="Acquire new books on its own"
                sub="Off, new books wait until someone acquires them"
                checked={settings["library.auto_acquire"] === "true"}
                disabled={server.busy}
                onChange={(on) => void server.save({ "library.auto_acquire": String(on) })}
              />
              <SwitchRow
                label="Replace a book when a better file comes out"
                sub="Asks each store once a day about the books you hold"
                checked={upgrades}
                disabled={server.busy}
                onChange={(on) => void server.save({ "library.upgrade_quality": String(on) })}
              />
              {upgrades ? (
                <TextRow
                  label="Replacements each day"
                  shown={`${limit} for each account`}
                  id="upgrade-limit"
                  field="For each account, each day"
                  hint={`From 1 to ${MAX_UPGRADES}.`}
                  inputMode="numeric"
                  stored={limit}
                  disabled={server.busy}
                  check={(value) => wholeNumberProblem(value, 1, MAX_UPGRADES)}
                  onSave={(value) =>
                    void server.save({ "library.upgrade_daily_limit": value.trim() })
                  }
                />
              ) : null}
            </Group>
            <Group title="Where they come from">
              <LinkRow href="/accounts" onOpen={onOpenAccounts}>
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="font-semibold text-ink">Store accounts</span>
                  <span className="text-ink/70">Each patron connects their own, in Accounts</span>
                </span>
              </LinkRow>
            </Group>
          </>
        );
      }}
    </ServerPageFrame>
  );
}
