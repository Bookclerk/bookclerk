import { useId, type FormEvent, type ReactNode } from "react";
import { ModelPicker } from "@/components/ModelPicker";
import { Actions, PickRow, Row, SwitchRow } from "@/components/settings/rows";
import { TextRow } from "@/components/settings/TextRow";
import { SettingsTableEditor } from "@/components/SettingsTableEditor";
import { Button } from "@/components/ui/button";
import type { PluginSettingOption, PluginSettingsGroup } from "@/lib/api";
import { useStoredDraft } from "@/lib/hooks";
import { isYes, optionProblem, optionShown } from "@/lib/plugins";

/** What {@link PluginOptionRow} shows. */
export interface PluginOptionRowProps {
  /** The plugin the setting belongs to. */
  plugin: PluginSettingsGroup;
  /** The setting. */
  option: PluginSettingOption;
  /** While something saves, or when it may not be changed. */
  disabled: boolean;
  /** Saves a text; answers true once it is saved. */
  onSave: (value: string) => Promise<boolean>;
}

/**
 * A setting whose editor is more than one line, with its own Save.
 *
 * @param props - `children` draws the editor from the draft.
 */
function DraftRow({
  option,
  shown,
  disabled,
  onSave,
  children,
}: {
  option: PluginSettingOption;
  shown: string;
  disabled: boolean;
  onSave: (value: string) => Promise<boolean>;
  children: (value: string, problem: string | undefined, set: (value: string) => void) => ReactNode;
}) {
  const [value, setValue] = useStoredDraft(option.value);
  const problem = optionProblem(option, value) ?? undefined;
  const changed = value !== option.value;
  function onSubmit(event: FormEvent) {
    event.preventDefault();
    if (changed && !problem) void onSave(value);
  }
  return (
    <Row label={option.label} value={shown}>
      <form className="flex flex-col gap-3.5" noValidate onSubmit={onSubmit}>
        <fieldset disabled={disabled} className="contents">
          {children(value, changed ? problem : undefined, setValue)}
          <Actions>
            <Button type="submit" variant="secondary" disabled={!changed || problem !== undefined}>
              Save
            </Button>
          </Actions>
        </fieldset>
      </form>
    </Row>
  );
}

/**
 * One setting of a plugin, in the form its kind asks for: a switch, a
 * choice, a line of text, a secret, a table or a model.
 *
 * @param props - See {@link PluginOptionRowProps}.
 */
export function PluginOptionRow({ plugin, option, disabled, onSave }: PluginOptionRowProps) {
  const id = useId();
  if (option.value_type === "boolean") {
    return (
      <SwitchRow
        label={option.label}
        checked={isYes(option.value)}
        disabled={disabled}
        onChange={(on) => void onSave(String(on))}
      />
    );
  }
  if (option.secret) {
    return (
      <TextRow
        label={option.label}
        shown={optionShown(option)}
        field={option.secret_set ? "New value" : "Value"}
        hint={
          option.secret_set
            ? "The stored one is never shown. What you save replaces it."
            : "Kept sealed once saved, and never shown again."
        }
        type="password"
        stored=""
        disabled={disabled}
        onSave={onSave}
      />
    );
  }
  if (option.value_type === "table") {
    return (
      <DraftRow option={option} shown={optionShown(option)} disabled={disabled} onSave={onSave}>
        {(value, problem, set) => (
          <SettingsTableEditor
            id={id}
            label={option.label}
            columns={option.columns ?? []}
            value={value}
            error={problem}
            onChange={set}
          />
        )}
      </DraftRow>
    );
  }
  const { models } = plugin;
  if (models && option.key === models.setting) {
    const chosen = models.models.find((model) => model.id === option.value)?.label;
    return (
      <DraftRow
        option={option}
        shown={chosen ?? optionShown(option)}
        disabled={disabled}
        onSave={onSave}
      >
        {(value, problem, set) => (
          <ModelPicker
            id={id}
            label={option.label}
            models={models}
            value={value}
            error={problem}
            onChange={set}
          />
        )}
      </DraftRow>
    );
  }
  if (option.choices?.length) {
    const known = option.choices.some((choice) => choice.value === option.value);
    return (
      <PickRow
        label={option.label}
        value={option.value}
        disabled={disabled}
        onChange={(e) => void onSave(e.target.value)}
      >
        {/* A stored value the plugin no longer offers, or none yet. */}
        {known ? null : <option value={option.value}>{option.value || "Not set"}</option>}
        {option.choices.map((choice) => (
          <option key={choice.value} value={choice.value}>
            {choice.label}
          </option>
        ))}
      </PickRow>
    );
  }
  return (
    <TextRow
      label={option.label}
      shown={optionShown(option)}
      field={option.label}
      inputMode={option.value_type === "number" ? "decimal" : undefined}
      stored={option.value}
      disabled={disabled}
      check={(value) => optionProblem(option, value)}
      onSave={onSave}
    />
  );
}
