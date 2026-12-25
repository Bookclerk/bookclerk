import { useState } from "react";
import { AddBranchDialog } from "@/components/AddBranchDialog";
import { MetersNote } from "@/components/BranchHealth";
import { LibraryConsentsPanel } from "@/components/LibraryConsentsPanel";
import { BranchCard, REMOVE_ENTRIES_QUESTION } from "@/components/settings/BranchCard";
import {
  Actions,
  CopyBox,
  Group,
  PageMessages,
  Row,
  SettingsTitle,
  SwitchRow,
} from "@/components/settings/rows";
import { useBranches, type Branches } from "@/components/settings/useBranches";
import { Button } from "@/components/ui/button";
import { fingerprintGroups, putBranchSettings, removeBranchTitles } from "@/lib/join";
import type { SettingsAccess } from "@/lib/settingsPages";

/**
 * How a new branch joins this library.
 *
 * @param props - `canAddOwn` is a signed-in patron, who can add their own.
 */
function NewBranches({ state, canAddOwn }: { state: Branches; canAddOwn: boolean }) {
  const { settings, busy, run } = state;
  if (!settings) return null;
  return (
    <Group
      title="New branches"
      sub={
        canAddOwn
          ? "For someone else's branch, open their page in All patrons and choose Add a branch."
          : "To invite a branch, open a patron's page in All patrons and choose Add a branch."
      }
    >
      <SwitchRow
        label="Let new branches join"
        sub="Off, no invitation or sign-in can add one. Those here keep working."
        checked={settings.enrollment}
        disabled={busy}
        onChange={(enrollment) => void run(() => putBranchSettings(enrollment))}
      />
      <div className="py-3.5">
        <CopyBox label="Address a new branch enters" value={settings.origin} />
        <p className="mt-1.5 text-ink/70">
          On the new server, choose Join a library and enter it. A server that will share this
          library&apos;s own PostgreSQL database joins the same way: pick shared branch when you
          approve it here.
        </p>
      </div>
      {settings.spki_fingerprint ? (
        <Row
          label="Certificate fingerprint"
          sub="This library uses its own certificate. The new server shows this too: check that both match before you go on there."
        >
          <code className="font-mono text-[0.9375rem]/6 text-ink [overflow-wrap:anywhere]">
            {fingerprintGroups(settings.spki_fingerprint).join(" ")}
          </code>
        </Row>
      ) : null}
      <Row
        label="Library key"
        sub="A new server shows this before it signs in. If the two do not match, something between that server and this library is answering in its place."
      >
        <code className="font-mono text-[0.9375rem]/6 text-ink [overflow-wrap:anywhere]">
          {fingerprintGroups(settings.library_key).join(" ")}
        </code>
      </Row>
    </Group>
  );
}

/**
 * Settings, Branches: every place this library runs, how a new one joins,
 * and the libraries this server is itself a branch of.
 *
 * @param props - `canAddOwn` is whether a patron is signed in, who can add
 *   a branch of their own.
 */
export function BranchesPage({
  access,
  canAddOwn,
  onSessionExpired,
}: {
  access: SettingsAccess;
  canAddOwn: boolean;
  onSessionExpired: () => void;
}) {
  const state = useBranches(access, onSessionExpired);
  const [adding, setAdding] = useState(false);
  const { branches, error, busy, run } = state;
  const showsBranches = access.hasNodes || access.ownsLibrary;
  const leftBehind =
    branches?.filter((branch) => (branch.books?.titles.detached ?? 0) > 0).length ?? 0;
  return (
    <>
      <SettingsTitle
        title="Branches"
        actions={
          access.ownsLibrary && canAddOwn ? (
            <Button type="button" onClick={() => setAdding(true)}>
              Add a branch
            </Button>
          ) : null
        }
      >
        The places this library runs. Each one can keep books, run plugins and share the work.
      </SettingsTitle>
      {error ? <PageMessages error={error} /> : null}
      {!showsBranches ? null : branches === null ? (
        error ? null : (
          <p className="text-ink/70" role="status">
            Loading…
          </p>
        )
      ) : branches.length === 0 ? (
        <p className="text-ink/70">You do not look after any branch yet.</p>
      ) : (
        branches.map((branch) => (
          <BranchCard key={branch.id} branch={branch} state={state} canRemove={access.operator} />
        ))
      )}
      {branches?.some((branch) => branch.node?.status) ? <MetersNote /> : null}
      {leftBehind > 1 ? (
        <Actions>
          <Button
            type="button"
            variant="secondary"
            disabled={busy}
            onClick={() => {
              if (window.confirm(REMOVE_ENTRIES_QUESTION)) void run(() => removeBranchTitles());
            }}
          >
            Remove all entries no longer shared
          </Button>
        </Actions>
      ) : null}
      {access.ownsLibrary ? <NewBranches state={state} canAddOwn={canAddOwn} /> : null}
      {access.sharesBranch ? (
        <LibraryConsentsPanel onSessionExpired={onSessionExpired} sharingOnly={!access.operator} />
      ) : null}
      <AddBranchDialog open={adding} onClose={() => setAdding(false)} />
    </>
  );
}
