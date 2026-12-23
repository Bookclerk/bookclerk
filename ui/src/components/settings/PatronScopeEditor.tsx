import { useCallback, useState } from "react";
import {
  Actions,
  Field,
  Fields,
  Group,
  PageMessages,
  PickField,
  PickRow,
  Row,
  SwitchRow,
} from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import {
  getDefaultScope,
  getUserScope,
  isApiError,
  putDefaultScope,
  putUserScope,
  type PatronScope,
  type RuleEffect,
  type ScopeField,
  type ScopeRule,
} from "@/lib/api";
import {
  MAX_SCOPE_RULES,
  RULE_EFFECTS,
  SCOPE_FIELDS,
  newRule,
  scopeProblem,
  scopeSummary,
} from "@/lib/patronScope";
import { useKeyChanged, useLoad } from "@/lib/hooks";

/** Whose scope the editor changes. */
export type PatronScopeTarget = { kind: "user"; userId: number } | { kind: "default" };

/** Props of {@link PatronScopeEditor}. */
export interface PatronScopeEditorProps {
  /** One patron, or the library's default. */
  target: PatronScopeTarget;
  /** True while the person may not change it. */
  disabled?: boolean;
}

/**
 * Edits which part of the library a patron sees: rules on genre, series,
 * author and narrator, each showing only matching books or hiding them.
 * For one patron it also switches between their own scope and the
 * library's default.
 */
export function PatronScopeEditor({ target, disabled = false }: PatronScopeEditorProps) {
  const [loaded, setLoaded] = useState(false);
  const [draft, setDraft] = useState<PatronScope>({ rules: [] });
  const [own, setOwn] = useState(false);
  const [applies, setApplies] = useState(true);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  // The version the scope was read at; a save sends it back so that
  // another Administrator's change since is refused rather than replaced.
  const [version, setVersion] = useState("");
  const userId = target.kind === "user" ? target.userId : null;

  // Another user's scope: hide the last one until it is read.
  const userIdChanged = useKeyChanged(userId);
  if (userIdChanged) {
    setLoaded(false);
    setError(null);
  }

  const read = useCallback(async () => {
    try {
      if (userId === null) {
        const res = await getDefaultScope();
        setDraft(res.scope);
        setVersion(res.version);
        setOwn(true);
      } else {
        const res = await getUserScope(userId);
        setDraft(res.scope);
        setVersion(res.version);
        setOwn(res.own);
        setApplies(res.applies);
      }
      setDirty(false);
      setLoaded(true);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The scope could not be read.");
    }
  }, [userId]);

  const load = useCallback(() => {
    setLoaded(false);
    setError(null);
    return read();
  }, [read]);

  useLoad(read);

  function edit(rules: ScopeRule[], explicit: PatronScope["explicit"] = draft.explicit) {
    setDraft({ rules, explicit });
    setDirty(true);
    setSaved(false);
  }

  function setRule(index: number, patch: Partial<ScopeRule>) {
    edit(draft.rules.map((rule, i) => (i === index ? { ...rule, ...patch } : rule)));
  }

  async function save(next: PatronScope | null) {
    setSaving(true);
    setError(null);
    try {
      if (userId === null) {
        const res = await putDefaultScope(next ?? { rules: [] }, version);
        setDraft(res.scope);
        setVersion(res.version);
      } else {
        const res = await putUserScope(userId, next, version);
        setDraft(res.scope);
        setVersion(res.version);
        setOwn(res.own);
      }
      setDirty(false);
      setSaved(true);
    } catch (err) {
      setError(
        isApiError(err) && err.status === 409
          ? "Someone else changed this scope since it was opened, so nothing was saved. Open it again to see their change."
          : isApiError(err)
            ? err.message
            : "The scope could not be saved.",
      );
    } finally {
      setSaving(false);
    }
  }

  const problem = scopeProblem(draft);
  const locked = disabled || saving || !loaded;
  const editable = own && !locked;

  return (
    <Group
      title={userId === null ? "What members see" : "What they see"}
      sub={
        userId === null
          ? "Members see this part of the library unless you give one their own. A member always sees the books from their own store accounts."
          : applies
            ? "A member always sees the books from their own store accounts."
            : "Owners and Administrators always see the whole library. What you set here applies if their role changes to Member."
      }
    >
      {error ? (
        <div className="space-y-2 py-3">
          <PageMessages error={error} />
          {loaded ? null : (
            <Button type="button" variant="secondary" onClick={() => void load()}>
              Try again
            </Button>
          )}
        </div>
      ) : null}
      {!loaded && !error ? <p className="py-4 text-ink/70">Loading…</p> : null}
      {loaded && userId !== null ? (
        <PickRow
          label="Books they see"
          sub={own ? undefined : scopeSummary(draft)}
          value={own ? "own" : "default"}
          disabled={locked}
          onChange={(e) => {
            if (e.target.value === "default") {
              void save(null);
              return;
            }
            setOwn(true);
            setDirty(true);
            setSaved(false);
          }}
        >
          <option value="default">Same as members</option>
          <option value="own">Their own rules</option>
        </PickRow>
      ) : null}
      {loaded && own ? (
        <SwitchRow
          label="Hide books marked explicit"
          checked={draft.explicit === "hide"}
          disabled={!editable}
          onChange={(hide) => edit(draft.rules, hide ? "hide" : "allow")}
        />
      ) : null}
      {loaded && own
        ? draft.rules.map((rule, index) => (
            <div key={index} className="flex flex-wrap items-end gap-x-2 gap-y-1.5 py-3">
              <div className="min-w-0 flex-1 basis-72">
                <Fields>
                  <PickField
                    label={`Rule ${index + 1}`}
                    value={rule.effect}
                    disabled={!editable}
                    onChange={(e) => setRule(index, { effect: e.target.value as RuleEffect })}
                  >
                    {RULE_EFFECTS.map((effect) => (
                      <option key={effect.value} value={effect.value}>
                        {effect.label}
                      </option>
                    ))}
                  </PickField>
                  <PickField
                    label="Match"
                    value={rule.field}
                    disabled={!editable}
                    onChange={(e) => setRule(index, { field: e.target.value as ScopeField })}
                  >
                    {SCOPE_FIELDS.map((field) => (
                      <option key={field.value} value={field.value}>
                        {field.label}
                      </option>
                    ))}
                  </PickField>
                  <Field
                    label="Value"
                    placeholder="Kids"
                    value={rule.value}
                    disabled={!editable}
                    onChange={(e) => setRule(index, { value: e.target.value })}
                  />
                </Fields>
              </div>
              <Button
                type="button"
                variant="ghost"
                className="min-h-10"
                aria-label={`Remove rule ${index + 1}`}
                disabled={!editable}
                onClick={() => edit(draft.rules.filter((_, i) => i !== index))}
              >
                Remove
              </Button>
            </div>
          ))
        : null}
      {loaded && own ? (
        <Row
          label={
            draft.rules.length > 0
              ? "How rules work together"
              : draft.explicit === "hide"
                ? "Every book not marked explicit shows"
                : "Every book shows"
          }
          sub="With a “Show only” rule, a book needs to match one of them. “Hide” always wins. Capitals don't matter."
        />
      ) : null}
      {loaded && own ? (
        <div className="py-3">
          <Actions>
            <Button
              type="button"
              variant="ghost"
              disabled={!editable || draft.rules.length >= MAX_SCOPE_RULES}
              onClick={() => edit([...draft.rules, newRule()])}
            >
              Add a rule
            </Button>
            <Button
              type="button"
              variant="secondary"
              disabled={!editable || !dirty || problem !== null}
              onClick={() => void save(draft)}
            >
              Save what {userId === null ? "members" : "they"} see
            </Button>
            <span className="text-ink/70" role="status">
              {saved && !dirty ? "Saved" : dirty && !problem ? "Not saved yet" : ""}
            </span>
            {dirty && problem ? <span className="text-brick-text">{problem}</span> : null}
          </Actions>
        </div>
      ) : null}
    </Group>
  );
}
