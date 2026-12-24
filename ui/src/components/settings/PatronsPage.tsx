import { useMemo, useState, type Dispatch, type FormEvent, type SetStateAction } from "react";
import { InviteNote } from "@/components/settings/InviteNote";
import { PatronAvatar } from "@/components/settings/PatronAvatar";
import { PendingRecoveries } from "@/components/settings/PendingRecoveries";
import {
  Actions,
  Field,
  Fields,
  Group,
  LinkRow,
  Note,
  PageMessages,
  PickField,
  Row,
  SettingsTitle,
  Tick,
} from "@/components/settings/rows";
import type { Recoveries } from "@/components/settings/usePendingRecoveries";
import { usePatronRefresh } from "@/components/settings/usePatronRefresh";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { bootstrapAdministrator, createUser, type AuthSession, type ListedUser } from "@/lib/api";
import { isOptionalEmailValid } from "@/lib/email";
import {
  assignableRoles,
  filterPatrons,
  isPlaybackNow,
  presenceKind,
  presenceLabel,
  roleName,
  type PatronFilter,
  type PatronTicket,
} from "@/lib/patrons";
import { pathForSettings } from "@/lib/settingsPages";
import { userDisplayLabel } from "@/lib/userLabel";

/** A form with nothing in it. */
const EMPTY_FORM = {
  role: "member",
  display_name: "",
  login_name: "",
  email: "",
  password: "",
  invite: true,
};

/**
 * The stores a patron has connected, counted.
 *
 * @param user - The patron.
 */
function storesLine(user: ListedUser): string {
  const count = user.integrations?.length ?? 0;
  return count === 0 ? "No stores" : count === 1 ? "1 store" : `${count} stores`;
}

/** What a patron is doing, as the end of their row shows it. */
function PatronActivity({ user }: { user: ListedUser }) {
  const kind = presenceKind(user);
  const tone =
    kind === "listening" || kind === "active"
      ? "bg-teal"
      : kind === "invited" || kind === "disabled"
        ? "bg-brick"
        : null;
  return (
    <span className="inline-flex items-center gap-1.5">
      {tone ? (
        <span className={`h-2 w-2 shrink-0 rounded-full ${tone}`} aria-hidden="true" />
      ) : null}
      {isPlaybackNow(user) ? "Listening now" : presenceLabel(user)}
    </span>
  );
}

/**
 * Settings, All patrons: who has an account here, adding one, and the ones
 * asking to come back without a second factor. A patron's row opens their
 * own page.
 *
 * @param props - The patrons and how to read them again, the pending
 *   recoveries, and `firstOwner` while the library has nobody yet: the form
 *   then adds its Owner.
 */
export function PatronsPage({
  users,
  setUsers,
  loading,
  loadError,
  firstOwner,
  session,
  recoveries,
  onOpenPatron,
  onUsersChanged,
}: {
  users: ListedUser[];
  setUsers: Dispatch<SetStateAction<ListedUser[]>>;
  loading: boolean;
  loadError: string | null;
  firstOwner: boolean;
  session: AuthSession | null;
  recoveries: Recoveries;
  onOpenPatron: (id: number) => void;
  onUsersChanged: () => Promise<void>;
}) {
  const [form, setForm] = useState(EMPTY_FORM);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [ticket, setTicket] = useState<PatronTicket | null>(null);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<PatronFilter>("all");
  usePatronRefresh(setUsers);

  const shown = useMemo(() => filterPatrons(users, query, filter), [users, query, filter]);
  const roles = assignableRoles(session);
  const role = roles.includes(form.role) ? form.role : (roles[0] ?? "member");

  function edit(change: Partial<typeof EMPTY_FORM>) {
    setForm((current) => ({ ...current, ...change }));
  }

  async function onAdd(event: FormEvent) {
    event.preventDefault();
    if (!isOptionalEmailValid(form.email)) {
      setError("Enter a valid email address.");
      return;
    }
    setBusy(true);
    setError(null);
    setNotice(null);
    // Someone else's link is never left beside this patron's notice.
    setTicket(null);
    const person = {
      display_name: form.display_name.trim() || undefined,
      login_name: form.login_name.trim() || undefined,
      email: form.email.trim() || undefined,
      password: form.password || undefined,
    };
    try {
      if (firstOwner) {
        const res = await bootstrapAdministrator(person);
        setTicket({
          ticket: res.claim_ticket,
          inviteUrl: res.invite_url,
          label: "Invitation for the owner",
        });
      } else {
        const res = await createUser({ ...person, role, mint_invite: form.invite });
        const name = userDisplayLabel(res.user);
        setNotice(
          res.invite_emailed
            ? `Added ${name}. The invitation went to ${res.user.email ?? "their address"}. It works once, for 7 days.`
            : `Added ${name}.`,
        );
        if (res.claim_ticket) {
          setTicket({
            ticket: res.claim_ticket,
            inviteUrl: res.invite_url,
            label: `Invitation for ${name}`,
          });
        }
      }
      setForm(EMPTY_FORM);
      await onUsersChanged();
    } catch (err) {
      setError(err instanceof Error ? err.message : "The patron could not be added.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <SettingsTitle title="Patrons">Everyone with an account at this library.</SettingsTitle>
      <PageMessages error={error ?? loadError} notice={notice} />
      {ticket ? <InviteNote ticket={ticket} /> : null}
      <PendingRecoveries recoveries={recoveries} onChanged={onUsersChanged} />
      {firstOwner ? (
        <Note tone="warn">
          Nobody has an account here yet. Add the library&apos;s Owner first, then sign in as them.
        </Note>
      ) : null}

      <Group label="Add a patron">
        <Row
          // The form opens by itself once the library turns out to be empty.
          key={firstOwner ? "owner" : "patron"}
          label={firstOwner ? "Add the owner" : "Add a patron"}
          id="add-patron"
          defaultOpen={firstOwner}
        >
          <form className="flex flex-col gap-3.5" onSubmit={(e) => void onAdd(e)}>
            <Fields>
              <Field
                label="Name"
                value={form.display_name}
                autoComplete="off"
                onChange={(e) => edit({ display_name: e.target.value })}
              />
              <Field
                label="Email"
                type="email"
                value={form.email}
                aria-invalid={!isOptionalEmailValid(form.email)}
                autoComplete="off"
                onChange={(e) => edit({ email: e.target.value })}
              />
              <Field
                label="Sign-in name"
                value={form.login_name}
                autoComplete="off"
                onChange={(e) => edit({ login_name: e.target.value })}
              />
              {firstOwner ? null : (
                <PickField
                  label="Role"
                  value={role}
                  onChange={(e) => edit({ role: e.target.value })}
                >
                  {roles.map((value) => (
                    <option key={value} value={value}>
                      {roleName(value)}
                    </option>
                  ))}
                </PickField>
              )}
              <Field
                label="Password"
                type="password"
                hint="Leave empty to let them choose."
                value={form.password}
                autoComplete="new-password"
                onChange={(e) => edit({ password: e.target.value })}
              />
            </Fields>
            {firstOwner ? null : (
              <Tick
                label="Make an invitation"
                sub="Mailed to them when mail to patrons is set up, otherwise a link for you to send"
                checked={form.invite}
                onChange={(invite) => edit({ invite })}
              />
            )}
            <Actions>
              <Button type="submit" variant="secondary" disabled={busy}>
                Add
              </Button>
            </Actions>
          </form>
        </Row>
      </Group>

      <Group label="Patrons">
        <div className="flex flex-wrap items-center gap-2.5 py-3">
          <Input
            type="search"
            aria-label="Find a patron"
            placeholder="Name, email or store"
            className="min-h-10 min-w-0 flex-1 basis-56 text-base"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <select
            aria-label="Status"
            className="min-h-10 rounded-md border border-ink/15 bg-card-strong px-2.5 text-base text-ink outline-none focus:border-teal focus:ring-2 focus:ring-teal/30"
            value={filter}
            onChange={(e) => setFilter(e.target.value as PatronFilter)}
          >
            <option value="all">Everyone</option>
            <option value="active">Active</option>
            <option value="invited">Never signed in</option>
            <option value="disabled">Turned off</option>
          </select>
          <p className="text-ink/70" role="status">
            {loading ? "" : `${shown.length} of ${users.length}`}
          </p>
        </div>
        {shown.length === 0 ? (
          <p className="py-6 text-center text-ink/70">
            {loading ? "Loading patrons…" : "No patron matches."}
          </p>
        ) : (
          shown.map((user) => (
            <LinkRow
              key={user.id}
              href={pathForSettings({ page: "patrons", patronId: user.id })}
              onOpen={() => onOpenPatron(user.id)}
            >
              <PatronAvatar user={user} />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate font-semibold text-ink">{userDisplayLabel(user)}</span>
                <span className="truncate text-ink/70">
                  {user.email?.trim() || user.login_name || "No sign-in name"}
                </span>
              </span>
              <span className="shrink-0 text-ink/70 lg:w-30">{roleName(user.role)}</span>
              <span className="hidden w-40 shrink-0 text-ink/70 lg:block">
                <PatronActivity user={user} />
              </span>
              <span className="hidden w-20 shrink-0 text-ink/70 lg:block">{storesLine(user)}</span>
            </LinkRow>
          ))
        )}
      </Group>
    </>
  );
}
