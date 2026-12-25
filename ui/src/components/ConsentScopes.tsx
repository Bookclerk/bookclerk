import type { ConsentScope } from "@/lib/api";
import { missingRequired, scopeLocked, toggleScope, type EarlierScopes } from "@/lib/consentScopes";
import { cn } from "@/lib/utils";

/** A scope's sentence, with the event names it quotes set as code. */
function Sentence({ text }: { text: string }) {
  return text.split("`").map((part, index) =>
    index % 2 === 1 ? (
      <code key={index} className="font-mono text-[0.9em]">
        {part}
      </code>
    ) : (
      part
    ),
  );
}

/** One scope: its checkbox, what it allows, and the plugin's reasons. */
function ScopeRow({
  row,
  checked,
  locked,
  disabled,
  onToggle,
}: {
  row: ConsentScope;
  checked: boolean;
  locked: boolean;
  disabled: boolean;
  onToggle: (on: boolean) => void;
}) {
  return (
    <label
      className={cn("flex items-start gap-2 text-sm", row.extends !== undefined && "ml-6")}
      title={row.scope}
    >
      <input
        type="checkbox"
        className="mt-0.5 h-4 w-4 shrink-0 accent-teal"
        checked={checked}
        disabled={disabled || locked}
        onChange={(e) => onToggle(e.target.checked)}
      />
      <span className="min-w-0 break-words text-ink">
        <Sentence text={row.sentence} />
        {row.required || row.sensitive ? (
          <span className="text-xs text-ink/70">
            {" · "}
            {[row.required ? "required" : null, row.sensitive ? "private" : null]
              .filter(Boolean)
              .join(" · ")}
          </span>
        ) : null}
        {row.reasons.map((reason) => (
          <span key={reason} className="block text-xs text-ink/70">
            Plugin&apos;s reason: {reason}
          </span>
        ))}
      </span>
    </label>
  );
}

/** Props for {@link ConsentScopes}. */
export interface ConsentScopesProps {
  /** The plugin's display name, for the warning about turning it off. */
  pluginName: string;
  /** The scopes the plugin asks for. */
  scopes: ConsentScope[];
  /** Scope names ticked now. */
  selected: string[];
  /** The stored grant; absent before the first approval. */
  earlier?: EarlierScopes;
  /** True while a request is in flight. */
  disabled: boolean;
  /** Receives the new ticked names. */
  onChange: (selected: string[]) => void;
}

/**
 * What a plugin learns and sends, one checkbox per consent scope. It draws
 * no heading or border of its own, so the page around it can place it.
 *
 * A scope the plugin needs is ticked and locked until it has been approved
 * once. After that it can be unticked, which turns the plugin off.
 */
export function ConsentScopes({
  pluginName,
  scopes,
  selected,
  earlier,
  disabled,
  onChange,
}: ConsentScopesProps) {
  const missing = missingRequired(scopes, selected);
  return (
    <div className="space-y-2 pt-1">
      <ul className="space-y-2">
        {scopes.map((row) => (
          <li key={row.scope}>
            <ScopeRow
              row={row}
              checked={selected.includes(row.scope)}
              locked={scopeLocked(row, earlier)}
              disabled={disabled}
              onToggle={(on) => onChange(toggleScope(scopes, selected, row.scope, on))}
            />
          </li>
        ))}
      </ul>
      {missing.length > 0 ? (
        <p role="alert" className="text-xs font-medium text-brick-text">
          {pluginName} cannot run without this:{" "}
          <Sentence text={missing.map((row) => row.sentence).join("; ")} />. Accepting turns{" "}
          {pluginName} off.
        </p>
      ) : null}
    </div>
  );
}
