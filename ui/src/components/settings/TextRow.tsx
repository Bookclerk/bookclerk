import { useId, type FormEvent, type HTMLAttributes, type ReactNode } from "react";
import { Actions, Field, Fields, Row } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { useStoredDraft } from "@/lib/hooks";

/** What {@link TextRow} shows. */
export interface TextRowProps {
  /** The setting's name. */
  label: string;
  /** A line under the name. */
  sub?: ReactNode;
  /** What the closed row says the value is. */
  shown: string;
  /** Names the row for the search box. */
  id?: string;
  /** The field's label, once the row is open. */
  field: string;
  /** A line under the field. */
  hint?: string;
  /** Shown in the empty field. */
  placeholder?: string;
  /** The value as stored. */
  stored: string;
  /**
   * The input's type; text when left out. Not `number`: a browser hands over
   * nothing for what it cannot read, and saving that clears the setting.
   */
  type?: "text" | "password" | "url";
  /** Which keys a phone offers. */
  inputMode?: HTMLAttributes<HTMLInputElement>["inputMode"];
  /** While something saves, or when it may not be changed. */
  disabled: boolean;
  /** Says what is wrong with a value, or `null`. */
  check?: (value: string) => string | null;
  /**
   * Called with the value to save. A secret's row empties its field once this
   * answers true: `stored` never changes for one, as it is never shown.
   */
  onSave: (value: string) => unknown;
}

/**
 * A row with one line of text and its own Save.
 *
 * @param props - See {@link TextRowProps}.
 */
export function TextRow({
  label,
  sub,
  shown,
  id,
  field,
  hint,
  placeholder,
  stored,
  type = "text",
  inputMode,
  disabled,
  check,
  onSave,
}: TextRowProps) {
  const [value, setValue] = useStoredDraft(stored);
  const problemId = useId();
  const problem = value === stored ? null : (check?.(value) ?? null);
  async function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (problem !== null || value === stored) return;
    const saved = await onSave(value);
    if (type === "password" && saved === true) setValue(stored);
  }
  return (
    <Row label={label} sub={sub} value={shown} id={id}>
      <form className="flex flex-col gap-3.5" noValidate onSubmit={(event) => void onSubmit(event)}>
        <fieldset disabled={disabled} className="contents">
          <Fields>
            <Field
              label={field}
              hint={hint}
              type={type}
              inputMode={inputMode}
              placeholder={placeholder}
              value={value}
              // Browsers fill a saved password into a secret despite "off".
              autoComplete={type === "password" ? "new-password" : "off"}
              spellCheck={false}
              aria-invalid={problem !== null || undefined}
              aria-errormessage={problem !== null ? problemId : undefined}
              onChange={(e) => setValue(e.target.value)}
            />
          </Fields>
          {problem !== null ? (
            <p id={problemId} className="font-semibold text-brick-text" role="alert">
              {problem}
            </p>
          ) : null}
          <Actions>
            <Button
              type="submit"
              variant="secondary"
              disabled={value === stored || problem !== null}
            >
              Save
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}
