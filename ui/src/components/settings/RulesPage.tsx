import { AdminControlsEditor } from "@/components/settings/AdminControlsEditor";
import { CollectionsEditor } from "@/components/settings/CollectionsEditor";
import { MemberControlsEditor } from "@/components/settings/MemberControlsEditor";
import { PatronScopeEditor } from "@/components/settings/PatronScopeEditor";
import { SettingsTitle } from "@/components/settings/rows";
import { SharingGroup } from "@/components/settings/SharingGroup";
import type { SettingsAccess } from "@/lib/settingsPages";

/**
 * Settings, What patrons can do: the library's choices for each role, what
 * patrons see of each other, which books members see, and the collections those rules can name.
 *
 * @param props - What the session may reach; only an Owner or the operator
 *   sees the choices for Administrators.
 */
export function RulesPage({ access }: { access: SettingsAccess }) {
  return (
    <>
      <SettingsTitle title="What patrons can do">
        These apply to everyone with the role, unless you change one patron.
      </SettingsTitle>
      <MemberControlsEditor target={{ kind: "default" }} />
      {access.ownsLibrary ? <AdminControlsEditor target={{ kind: "default" }} /> : null}
      <SharingGroup whose="library" />
      <PatronScopeEditor target={{ kind: "default" }} />
      <CollectionsEditor />
    </>
  );
}
