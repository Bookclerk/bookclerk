import { ClerkCardsPanel } from "@/components/ClerkCardsPanel";
import { CatalogListingGroup } from "@/components/settings/CatalogListingGroup";
import { LinkedLibrariesGroup } from "@/components/settings/LinkedLibrariesGroup";
import { SettingsTitle } from "@/components/settings/rows";
import type { SettingsAccess } from "@/lib/settingsPages";

/**
 * Settings, Other libraries: the patron's own links to the libraries this
 * server is a branch of, this server's library cards, and whether joined
 * libraries hear about the patron's books.
 *
 * @param props - What the session may reach, and what to do once it ended.
 */
export function OtherLibrariesPage({
  access,
  onSessionExpired,
}: {
  access: SettingsAccess;
  onSessionExpired: () => void;
}) {
  return (
    <>
      <SettingsTitle title="Other libraries">
        Libraries you also belong to, and what stays in step between them.
      </SettingsTitle>
      {access.ownAccount ? <LinkedLibrariesGroup /> : null}
      {access.sharesBranch ? (
        <ClerkCardsPanel onSessionExpired={onSessionExpired} canJoin={access.operator} />
      ) : null}
      {access.ownAccount ? <CatalogListingGroup /> : null}
    </>
  );
}
