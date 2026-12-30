import { useState, type Dispatch, type FormEvent, type SetStateAction } from "react";
import { AddBranchDialog } from "@/components/AddBranchDialog";
import { AdminControlsEditor } from "@/components/settings/AdminControlsEditor";
import { InviteNote } from "@/components/settings/InviteNote";
import { MemberControlsEditor } from "@/components/settings/MemberControlsEditor";
import { PatronAvatar } from "@/components/settings/PatronAvatar";
import { PatronScopeEditor } from "@/components/settings/PatronScopeEditor";
import {
  Actions,
  Field,
  Fields,
  Group,
  Note,
  PageMessages,
  PickRow,
  Row,
  SettingsTitle,
  SwitchRow,
} from "@/components/settings/rows";
import { usePatronRefresh } from "@/components/settings/usePatronRefresh";
import { Button } from "@/components/ui/button";
import {
  deleteUser,
  emailUserInvite,
  isApiError,
  mintUserClaimTicket,
  patchUser,
  resetUserPassword,
  startImpersonate,
  type AuthSession,
  type ListedUser,
} from "@/lib/api";
import { emailProblemWords } from "@/lib/deliveries";
import { isOptionalEmailValid } from "@/lib/email";
import { useStoredDraft } from "@/lib/hooks";
import {
  assignableRoles,
  canManagePatron,
  formatWhen,
  isLastOwner,
  isPlaybackNow,
  presenceLabel,
  roleName,
  type PatronTicket,
} from "@/lib/patrons";
import { pathForSettings, type SettingsAccess } from "@/lib/settingsPages";
import { userDisplayLabel } from "@/lib/userLabel";

/** What {@link PatronPage} and its parts are given. */
interface PatronPageProps {
  /** Whose page it is. */
  patronId: number;
  /** Every patron, as last read. */
  users: ListedUser[];
  /** Stores the patrons. */
  setUsers: Dispatch<SetStateAction<ListedUser[]>>;
  /** True until the first read of the patrons answers. */
  loading: boolean;
  /** Why the patrons could not be read, if they could not. */
  loadError: string | null;
  /** What the session may reach. */
  access: SettingsAccess;
  /** Who is signed in. */
  session: AuthSession | null;
  /** Opens the list of patrons. */
  onOpenPatrons: () => void;
  /** Reads the session again. */
  onSessionChange?: () => void | Promise<void>;
  /** Reads the patrons again. */
  onUsersChanged: () => Promise<void>;
}

/**
 * Settings, one patron: their role and sign-in, what they may do and see,
 * and what can be done for them.
 *
 * @param props - See {@link PatronPageProps}.
 */
export function PatronPage(props: PatronPageProps) {
  const { patronId, users, setUsers, loading, loadError, onOpenPatrons } = props;
  usePatronRefresh(setUsers);
  const patron = users.find((u) => u.id === patronId);
  const back = {
    label: "Patrons",
    href: pathForSettings({ page: "patrons" }),
    onOpen: onOpenPatrons,
  };
  if (!patron) {
    return (
      <>
        <SettingsTitle title={loading ? "Patron" : "No such patron"} back={back} />
        <PageMessages error={loadError} />
        {loading ? (
          <p className="text-ink/70">Loading…</p>
        ) : loadError ? null : (
          <Note>Nobody has this address. They may have been deleted.</Note>
        )}
      </>
    );
  }
  return <PatronDetails key={patron.id} {...props} patron={patron} back={back} />;
}

/**
 * The page once the patron is known.
 *
 * @param props - The page's own, with the patron and the way back.
 */
function PatronDetails({
  patron,
  back,
  users,
  setUsers,
  access,
  session,
  onOpenPatrons,
  onSessionChange,
  onUsersChanged,
}: PatronPageProps & {
  patron: ListedUser;
  back: { label: string; href: string; onOpen: () => void };
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [ticket, setTicket] = useState<(PatronTicket & { mayEmail: boolean }) | null>(null);
  const [addingBranch, setAddingBranch] = useState(false);
  const [name, setName] = useStoredDraft(patron.display_name ?? "");
  const [login, setLogin] = useStoredDraft(patron.login_name ?? "");
  const [email, setEmail] = useStoredDraft(patron.email ?? "");

  const currentUserId = session?.user?.id;
  const isSelf = currentUserId != null && patron.id === currentUserId;
  const label = userDisplayLabel(patron);
  const roles = assignableRoles(session);
  const editable = canManagePatron(session, patron, currentUserId);
  const active = patron.status !== "disabled";
  const lastOwner = isLastOwner(users, patron);
  // Only an Owner or the operator says what Administrators may do.
  const setsAdministrators =
    access.operator || session?.role === "owner" || session?.elevated === true;
  const canAddBranch =
    patron.status === "active" && (access.operator || session?.role === "owner" || isSelf);
  const seen = patron.last_seen_at ?? patron.last_active_at;
  const nameChanged =
    name !== (patron.display_name ?? "") ||
    login !== (patron.login_name ?? "") ||
    email !== (patron.email ?? "");

  /**
   * Runs one change with the page's messages around it.
   *
   * @param work - The change.
   * @param failed - What to say when it fails without a reason.
   * @param conflict - What a 409 means for this change.
   * @returns Whether it worked.
   */
  async function run(
    work: () => Promise<unknown>,
    failed: string,
    conflict?: string,
  ): Promise<boolean> {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await work();
      return true;
    } catch (err) {
      setError(
        conflict && isApiError(err) && err.status === 409
          ? conflict
          : err instanceof Error
            ? err.message
            : failed,
      );
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function change(patch: Parameters<typeof patchUser>[1]): Promise<boolean> {
    const saved = await run(
      async () => {
        const res = await patchUser(patron.id, patch);
        setUsers((current) => current.map((u) => (u.id === patron.id ? { ...u, ...res.user } : u)));
      },
      "The change could not be saved.",
      "The library needs at least one active Owner.",
    );
    // A refused change may mean the page was out of date.
    if (!saved) await onUsersChanged().catch(() => undefined);
    return saved;
  }

  async function onSaveNames(event: FormEvent) {
    event.preventDefault();
    if (!isOptionalEmailValid(email)) {
      setError("Enter a valid email address.");
      return;
    }
    const patch: Parameters<typeof patchUser>[1] = {};
    if (name !== (patron.display_name ?? "")) patch.display_name = name;
    if (login !== (patron.login_name ?? "")) patch.login_name = login;
    if (email !== (patron.email ?? "")) patch.email = email;
    if (await change(patch)) setNotice("Saved.");
  }

  const onReset = () =>
    run(async () => {
      const res = await resetUserPassword(patron.id);
      setTicket({
        ticket: res.claim_ticket,
        inviteUrl: res.invite_url,
        label: `Password reset for ${label}`,
        mayEmail: true,
      });
    }, "The password could not be reset.");

  const onInvite = () =>
    run(async () => {
      const res = await mintUserClaimTicket(patron.id);
      setTicket({
        ticket: res.claim_ticket,
        inviteUrl: res.invite_url,
        label: `Invitation for ${label}`,
        mayEmail: false,
      });
    }, "An invitation could not be made.");

  async function onEmailInvite() {
    const sent = await run(
      () => emailUserInvite(patron.id),
      "The invitation could not be emailed.",
    );
    if (!sent) return;
    setTicket(null);
    setNotice(
      `Invitation emailed to ${patron.email ?? "their address"}. Earlier links stop working once it is sent.`,
    );
  }

  async function onDelete() {
    if (
      !window.confirm(
        `Delete ${label}? Their wishlist and store accounts are removed. Books already in the library stay.`,
      )
    ) {
      return;
    }
    const deleted = await run(
      () => deleteUser(patron.id),
      "The account could not be deleted.",
      "The library needs at least one active Owner.",
    );
    if (!deleted) return;
    setUsers((current) => current.filter((u) => u.id !== patron.id));
    onOpenPatrons();
  }

  const stores = patron.integrations ?? [];
  const identities = patron.identities ?? [];

  return (
    <>
      <SettingsTitle title={label} back={back} />
      <PageMessages error={error} notice={notice} />
      {ticket ? (
        <InviteNote
          ticket={ticket}
          mailTo={ticket.mayEmail && active ? (patron.email ?? undefined) : undefined}
          busy={busy}
          onEmail={() => void onEmailInvite()}
        />
      ) : null}

      <div className="flex flex-wrap items-center gap-x-4.5 gap-y-3">
        <PatronAvatar user={patron} large />
        <div className="min-w-0 flex-1 basis-52">
          <p className="font-semibold text-ink [overflow-wrap:anywhere]">
            {patron.email?.trim() || patron.login_name || "No email"}
          </p>
          <p className="text-ink/70">
            {isPlaybackNow(patron) ? "Listening now" : presenceLabel(patron)}
            {seen ? `. Last seen ${formatWhen(seen)}` : ""}
          </p>
          {patron.listening ? (
            <p className="text-ink/70">
              {isPlaybackNow(patron) ? "Playing" : "Last played"}{" "}
              {patron.listening.title?.trim() || "a book without a title"} in{" "}
              {patron.listening.provider}
            </p>
          ) : null}
        </div>
      </div>
      {isSelf ? (
        <Note>This is you. Your picture, password and passkeys are in Your account.</Note>
      ) : editable ? null : (
        <Note>Only someone with a higher role can change this account.</Note>
      )}

      <Group title="Account">
        <PickRow
          label="Role"
          sub={lastOwner ? "The only active Owner, so this can't change yet" : undefined}
          value={patron.role}
          disabled={busy || !editable || lastOwner}
          onChange={(e) => void change({ role: e.target.value })}
        >
          {roles.includes(patron.role) ? null : (
            <option value={patron.role}>{roleName(patron.role)}</option>
          )}
          {roles.map((role) => (
            <option key={role} value={role}>
              {roleName(role)}
            </option>
          ))}
        </PickRow>
        <SwitchRow
          label="Can sign in"
          sub="Off signs them out everywhere and keeps the account"
          checked={active}
          disabled={busy || !editable || lastOwner}
          onChange={(on) => void change({ status: on ? "active" : "disabled" })}
        />
        <Row
          label="Name and email"
          sub={emailProblemWords(patron.email_problem)}
          value={
            patron.email?.trim()
              ? patron.email_verified
                ? "Email verified"
                : "Email not verified"
              : "No email"
          }
        >
          <form className="flex flex-col gap-3.5" onSubmit={(e) => void onSaveNames(e)}>
            <Fields>
              <Field
                label="Name"
                value={name}
                autoComplete="off"
                disabled={busy || !editable}
                onChange={(e) => setName(e.target.value)}
              />
              <Field
                label="Sign-in name"
                value={login}
                autoComplete="off"
                disabled={busy || !editable}
                onChange={(e) => setLogin(e.target.value)}
              />
              <Field
                label="Email"
                type="email"
                value={email}
                autoComplete="off"
                aria-invalid={!isOptionalEmailValid(email)}
                disabled={busy || !editable}
                onChange={(e) => setEmail(e.target.value)}
              />
            </Fields>
            <Actions>
              <Button
                type="submit"
                variant="secondary"
                disabled={busy || !editable || !nameChanged || !isOptionalEmailValid(email)}
              >
                Save
              </Button>
            </Actions>
          </form>
        </Row>
        <Row
          label="Stores"
          value={
            stores.length === 0
              ? "None"
              : stores.map((s) => (s.label ? `${s.source} (${s.label})` : s.source)).join(", ")
          }
        />
        <Row
          label="Signs in with"
          value={
            [
              patron.has_password ? "Password" : null,
              ...identities
                .filter((i) => i.provider !== "local")
                .map((i) => {
                  const provider = i.provider.replace(/^oidc:/, "");
                  return i.label ? `${provider} (${i.label})` : provider;
                }),
            ]
              .filter(Boolean)
              .join(", ") || "Nothing yet"
          }
        />
        <Row label="Get them back in">
          <p className="text-ink/70">
            Resetting the password makes a link to choose a new one. An invitation lets them in
            without one.
          </p>
          <Actions>
            <Button
              type="button"
              variant="secondary"
              disabled={busy || !editable}
              onClick={() => void onReset()}
            >
              Reset password
            </Button>
            <Button
              type="button"
              variant="ghost"
              disabled={busy || !active || !editable}
              onClick={() => void onInvite()}
            >
              Make an invitation link
            </Button>
            {patron.email ? (
              <Button
                type="button"
                variant="ghost"
                disabled={busy || !active || !editable}
                onClick={() => void onEmailInvite()}
              >
                Email an invitation
              </Button>
            ) : null}
          </Actions>
        </Row>
      </Group>

      {setsAdministrators && patron.role === "administrator" && !isSelf ? (
        <AdminControlsEditor target={{ kind: "user", userId: patron.id }} disabled={busy} />
      ) : null}
      {editable && !isSelf ? (
        <>
          <MemberControlsEditor
            key={`controls-${patron.role}`}
            target={{ kind: "user", userId: patron.id }}
            disabled={busy}
          />
          <PatronScopeEditor
            key={`scope-${patron.role}`}
            target={{ kind: "user", userId: patron.id }}
            disabled={busy}
          />
        </>
      ) : null}

      <Group title="More">
        {canAddBranch ? (
          <Row
            label={`Add a branch for ${label}`}
            action={
              <Button type="button" variant="secondary" onClick={() => setAddingBranch(true)}>
                Add a branch
              </Button>
            }
          />
        ) : null}
        <Row
          label={`See the library as ${label}`}
          sub={
            access.operator
              ? "A bar across the top shows it until you stop"
              : "Needs operator access, which an Owner turns on in Your account"
          }
          action={
            access.operator ? (
              <Button
                type="button"
                variant="secondary"
                disabled={busy || session?.impersonating?.user_id === patron.id}
                onClick={() =>
                  void run(async () => {
                    await startImpersonate(patron.id);
                    await onSessionChange?.();
                  }, "Could not start.")
                }
              >
                Start
              </Button>
            ) : undefined
          }
        />
        <Row
          label="Delete this account"
          sub={
            isSelf
              ? "Delete your own in Your account"
              : "Removes their wishlist and store accounts. Books stay"
          }
          danger
          action={
            <Button
              type="button"
              variant="danger"
              disabled={busy || isSelf || !editable || lastOwner}
              onClick={() => void onDelete()}
            >
              Delete
            </Button>
          }
        />
      </Group>
      <AddBranchDialog
        open={addingBranch}
        onClose={() => setAddingBranch(false)}
        userId={patron.id}
        userLabel={label}
      />
    </>
  );
}
