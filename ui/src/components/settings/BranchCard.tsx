import { useCallback, useId, useState, type FormEvent } from "react";
import { BranchConfirmButtons, BranchConfirmFields } from "@/components/BranchConfirm";
import { BranchDetails, BranchMeters, KindTag, LiveState } from "@/components/BranchHealth";
import {
  Actions,
  Field,
  Fields,
  PickField,
  Row,
  SwitchRow,
  Tick,
} from "@/components/settings/rows";
import { TextRow } from "@/components/settings/TextRow";
import type { Branches } from "@/components/settings/useBranches";
import { Button } from "@/components/ui/button";
import {
  putNodeLabels,
  putNodeOwner,
  putNodeRuntime,
  type ConfigNodeView,
  type ListedUser,
} from "@/lib/api";
import {
  branchFacts,
  branchKind,
  branchName,
  budgetProblem,
  budgetSummary,
  type Branch,
} from "@/lib/branches";
import { useLoad, useStoredDraft } from "@/lib/hooks";
import {
  branchSharingSummary,
  branchTitlesNote,
  confirmBranch,
  joinErrorMessage,
  listBranchInvites,
  proveBranchStepUp,
  putBranchMembersBooks,
  removeBranchTitles,
  removeSharedBranch,
  type BranchRowView,
  type StepUpMethod,
} from "@/lib/join";
import { ownerName } from "@/lib/nodeFormat";
import { parseConstraints } from "@/lib/placement";

/** Asked before a branch's leftover entries go. */
export const REMOVE_ENTRIES_QUESTION =
  "Remove these entries from the library? Files that already arrived stay where they are.";

/**
 * The books a branch brings to the library.
 *
 * @param props - `row` is what it shares; `run` makes a change.
 */
function BooksRow({ row, busy, run }: { row: BranchRowView } & Pick<Branches, "busy" | "run">) {
  const { detached } = row.titles;
  return (
    <Row
      label="Books it brings"
      sub={branchSharingSummary(row)}
      value={branchTitlesNote(row.titles, row.joined) ?? "None"}
    >
      {row.joined ? (
        <Tick
          label="Acquire every member's books from this branch"
          sub="Also takes the books its members downloaded there, when the branch lists them and they have not opted out. Otherwise only its owner's books arrive, and any you request."
          checked={row.acquire_members_books === true}
          disabled={busy}
          onChange={(acquire) => void run(() => putBranchMembersBooks(row.node_id, acquire))}
        />
      ) : null}
      {detached > 0 ? (
        <>
          <p className="max-w-[70ch] text-ink/70">
            Books it stopped sharing stay here, marked, until you remove their entries.
          </p>
          <Actions>
            <Button
              type="button"
              variant="secondary"
              disabled={busy}
              onClick={() => {
                if (window.confirm(REMOVE_ENTRIES_QUESTION)) {
                  void run(() => removeBranchTitles(row.node_id));
                }
              }}
            >
              Remove {detached} {detached === 1 ? "entry" : "entries"}
            </Button>
          </Actions>
        </>
      ) : null}
    </Row>
  );
}

/**
 * Lets a branch that joined before its owner became an Owner or Administrator
 * run every patron's work, once they confirm it with a second factor.
 *
 * @param props - `operator` is a session that needs no confirmation.
 */
function ConfirmRow({
  node,
  operator,
  busy,
  run,
}: { node: ConfigNodeView; operator: boolean } & Pick<Branches, "busy" | "run">) {
  // `undefined` until it is known how this patron confirms.
  const [confirmBy, setConfirmBy] = useState<StepUpMethod[] | null | undefined>(
    operator ? null : undefined,
  );
  const [code, setCode] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const load = useCallback(async () => {
    if (operator) return;
    try {
      setConfirmBy((await listBranchInvites(true)).step_up);
    } catch (err) {
      setProblem(joinErrorMessage(err, "Could not read how you can confirm it."));
    }
  }, [operator]);
  useLoad(load);
  function onConfirm(method?: StepUpMethod) {
    void run(async () => {
      const proof = method ? await proveBranchStepUp(method, code) : undefined;
      setCode("");
      await confirmBranch(node.node_id, proof);
    });
  }
  return (
    <Row
      label="Confirm this branch"
      sub={
        operator
          ? "It joined before its owner could manage the library, so it runs only their own work."
          : "It joined before you could manage the library, so it runs only your own work."
      }
      defaultOpen
    >
      <p className="max-w-[70ch] text-ink/70">
        Confirmed, it may also scan and download for every patron, and receives their store sign-ins
        to do so. Remove it instead if you don&apos;t know it.
      </p>
      {confirmBy ? (
        <BranchConfirmFields confirmBy={confirmBy} code={code} onCode={setCode} busy={busy} />
      ) : null}
      {problem ? (
        <p className="font-semibold text-brick-text" role="alert">
          {problem}
        </p>
      ) : null}
      {confirmBy === undefined ? null : (
        <Actions>
          <BranchConfirmButtons
            confirmBy={confirmBy}
            code={code}
            disabled={busy}
            label="Confirm branch"
            onConfirm={onConfirm}
          />
        </Actions>
      )}
    </Row>
  );
}

/**
 * A branch's name and, for the operator, who looks after it.
 *
 * @param props - `owners` are the patrons who may be chosen.
 */
function NameRow({
  node,
  owners,
  assigns,
  busy,
  run,
}: {
  node: ConfigNodeView;
  owners: ListedUser[];
  assigns: boolean;
} & Pick<Branches, "busy" | "run">) {
  const storedOwner = node.owner ? String(node.owner.user_id) : "";
  const [name, setName] = useStoredDraft(node.runtime.label);
  const [owner, setOwner] = useStoredDraft(storedOwner);
  const renamed = name.trim() !== node.runtime.label;
  const moved = owner !== storedOwner;
  function onSubmit(event: FormEvent) {
    event.preventDefault();
    void run(async () => {
      if (renamed) await putNodeRuntime(node.node_id, { label: name.trim() });
      if (moved) await putNodeOwner(node.node_id, owner === "" ? null : Number(owner));
    });
  }
  return (
    <Row
      label={assigns ? "Name and owner" : "Name"}
      sub={!assigns && node.owner ? `Looked after by ${ownerName(node.owner)}` : undefined}
      value={assigns ? (node.owner ? ownerName(node.owner) : "No owner") : node.runtime.label}
    >
      <form className="flex flex-col gap-3.5" onSubmit={onSubmit}>
        <Fields>
          <Field
            label="Name"
            placeholder="Optional"
            value={name}
            autoComplete="off"
            disabled={busy}
            onChange={(e) => setName(e.target.value)}
          />
          {assigns ? (
            <PickField
              label="Owner"
              value={owner}
              disabled={busy}
              onChange={(e) => setOwner(e.target.value)}
            >
              <option value="">No owner</option>
              {node.owner && !owners.some((user) => user.id === node.owner?.user_id) ? (
                <option value={node.owner.user_id}>
                  {ownerName(node.owner)} (cannot look after branches)
                </option>
              ) : null}
              {owners.map((user) => (
                <option key={user.id} value={user.id}>
                  {user.display_name || user.login_name || `Patron ${user.id}`}
                </option>
              ))}
            </PickField>
          ) : null}
        </Fields>
        {assigns ? (
          <p className="text-ink/70">
            The owner may change its name, how much plugins may use, and whether it takes new work.
          </p>
        ) : null}
        <Actions>
          <Button type="submit" variant="secondary" disabled={busy || !(renamed || moved)}>
            Save
          </Button>
        </Actions>
      </form>
    </Row>
  );
}

/**
 * The share of a branch's machine plugins may use.
 *
 * @param props - The branch's node and how to change it.
 */
function BudgetRow({ node, busy, run }: { node: ConfigNodeView } & Pick<Branches, "busy" | "run">) {
  const storedCpu = String(node.runtime.cpu_budget_percent);
  const storedMemory = String(node.runtime.memory_budget_percent);
  const [cpu, setCpu] = useStoredDraft(storedCpu);
  const [memory, setMemory] = useStoredDraft(storedMemory);
  const problemId = useId();
  const cpuProblem = budgetProblem(cpu);
  const memoryProblem = budgetProblem(memory);
  const problem = cpuProblem ?? memoryProblem;
  const changed = cpu !== storedCpu || memory !== storedMemory;
  function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (problem !== null || !changed) return;
    void run(() =>
      putNodeRuntime(node.node_id, {
        cpu_budget_percent: Number(cpu),
        memory_budget_percent: Number(memory),
      }),
    );
  }
  return (
    <Row label="Most it may use for plugins" value={budgetSummary(node.runtime)}>
      <form className="flex flex-col gap-3.5" noValidate onSubmit={onSubmit}>
        <Fields>
          <Field
            label="Processor, percent"
            inputMode="numeric"
            value={cpu}
            disabled={busy}
            aria-invalid={cpuProblem !== null || undefined}
            aria-errormessage={cpuProblem === null ? undefined : problemId}
            onChange={(e) => setCpu(e.target.value)}
          />
          <Field
            label="Memory, percent"
            inputMode="numeric"
            value={memory}
            disabled={busy}
            aria-invalid={memoryProblem !== null || undefined}
            aria-errormessage={memoryProblem === null ? undefined : problemId}
            onChange={(e) => setMemory(e.target.value)}
          />
        </Fields>
        {problem === null ? null : (
          <p id={problemId} className="font-semibold text-brick-text" role="alert">
            {problem}
          </p>
        )}
        <Actions>
          <Button type="submit" variant="secondary" disabled={busy || !changed || problem !== null}>
            Save
          </Button>
        </Actions>
      </form>
    </Row>
  );
}

/**
 * Takes a shared branch off the library, once it has stopped.
 *
 * @param props - `canRemove` is the operator's.
 */
function RemoveRow({
  node,
  name,
  canRemove,
  busy,
  run,
}: { node: ConfigNodeView; name: string; canRemove: boolean } & Pick<Branches, "busy" | "run">) {
  if (!canRemove || node.live) {
    return (
      <Row
        label="Remove it"
        sub={
          canRemove
            ? "Stop Bookclerk on that computer first."
            : "Needs operator access, in Your account, because its records are deleted."
        }
      />
    );
  }
  return (
    <Row label="Remove it" danger>
      <p className="max-w-[70ch] text-ink/70">
        The library stays here. Its copies of books stay on that computer until you delete them.
      </p>
      <Actions>
        <Button
          type="button"
          variant="danger"
          disabled={busy}
          onClick={() => {
            if (window.confirm(`Remove ${name} from this library?`)) {
              void run(
                () => removeSharedBranch(node.node_id),
                "Only the operator can remove a shared branch. Turn on operator access in Your account, then try again.",
              );
            }
          }}
        >
          Remove this branch
        </Button>
      </Actions>
    </Row>
  );
}

/**
 * One branch: how it does, the books it brings and what may be changed.
 *
 * @param props - `canRemove` is whether this session is the operator.
 */
export function BranchCard({
  branch,
  state,
  canRemove,
}: {
  branch: Branch;
  state: Branches;
  canRemove: boolean;
}) {
  const headingId = useId();
  const { node, books } = branch;
  const { busy, run, capabilities, owners } = state;
  const name = branchName(branch);
  const kind = branchKind(branch);
  const facts = branchFacts(branch);
  const labels = node?.labels.join(", ") ?? "";
  return (
    <section
      aria-labelledby={headingId}
      className="divide-y divide-ink/10 rounded-xl bg-card px-3.5 shadow-sm ring-1 ring-ink/5 md:px-5"
    >
      <div className="flex flex-col gap-3.5 py-4">
        <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-1">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1">
              <h2
                id={headingId}
                className="font-display text-xl font-semibold text-ink [overflow-wrap:anywhere]"
              >
                {name}
              </h2>
              {kind ? <KindTag>{kind}</KindTag> : null}
            </div>
            {facts ? <p className="text-ink/70">{facts}</p> : null}
          </div>
          {node ? (
            <LiveState
              live={node.live}
              heard={node.status?.heartbeat_at}
              resting={!node.runtime.schedulable}
            />
          ) : books?.joined && books.live !== undefined ? (
            <LiveState live={books.live} heard={books.last_heard_at} />
          ) : null}
        </div>
        {node?.status ? (
          <BranchMeters status={node.status} live={node.live} />
        ) : node ? (
          <p className="text-ink/70">It has not reported how it does yet.</p>
        ) : null}
      </div>
      {node?.needs_confirmation && books?.joined !== false ? (
        <ConfirmRow node={node} operator={capabilities?.scope === "all"} busy={busy} run={run} />
      ) : null}
      {books ? <BooksRow row={books} busy={busy} run={run} /> : null}
      {node && branch.editable && capabilities?.can_edit_runtime ? (
        <>
          <NameRow
            node={node}
            owners={owners}
            assigns={capabilities.can_assign_owner}
            busy={busy}
            run={run}
          />
          <BudgetRow node={node} busy={busy} run={run} />
        </>
      ) : null}
      {node && branch.editable && capabilities?.can_edit_labels ? (
        <TextRow
          label="Labels"
          shown={labels || "None"}
          field="Labels"
          hint="A plugin can be kept to branches with a label."
          placeholder="nas, zone=eu"
          stored={labels}
          disabled={busy}
          onSave={(text) => void run(() => putNodeLabels(node.node_id, parseConstraints(text)))}
        />
      ) : labels ? (
        <Row label="Labels" value={labels} />
      ) : null}
      {node && branch.editable && capabilities?.can_edit_runtime ? (
        <SwitchRow
          label="Take no new work"
          sub="Moves its plugins to other branches. Those placed by hand keep running."
          checked={!node.runtime.schedulable}
          disabled={busy}
          onChange={(rest) => void run(() => putNodeRuntime(node.node_id, { schedulable: !rest }))}
        />
      ) : null}
      {node?.status?.gpu_model && branch.editable && capabilities?.can_edit_runtime ? (
        <SwitchRow
          label="Let plugins use the graphics card"
          sub={`${node.status.gpu_model}. A plugin that computes on it reaches the card's driver.`}
          checked={node.runtime.gpu !== false}
          disabled={busy}
          onChange={(gpu) => void run(() => putNodeRuntime(node.node_id, { gpu }))}
        />
      ) : null}
      {node ? (
        <Row label="About this branch">
          <BranchDetails node={node} />
        </Row>
      ) : null}
      {node && node.kind === "shared" && !node.this_node ? (
        <RemoveRow node={node} name={name} canRemove={canRemove} busy={busy} run={run} />
      ) : null}
    </section>
  );
}
