import { PickRow, SwitchRow } from "@/components/settings/rows";

/** Follow the library's choice for the role, or set it for one patron. */
type Choice = "default" | "on" | "off";

/**
 * What patrons may do, one row each: a switch for the library's choice for a
 * role, or for one patron a choice between following it, yes and no.
 *
 * @param props - The controls with their texts, the library's choices, and
 *   `patron` when the rows are one patron's own.
 */
export function ControlRows<C extends string>({
  controls,
  defaults,
  disabled,
  patron,
  onDefault,
}: {
  controls: readonly { control: C; label: string; detail: string }[];
  defaults: Record<C, boolean>;
  disabled: boolean;
  patron?: {
    choice: (control: C) => Choice;
    followLabel: (allowed: boolean) => string;
    onChoose: (control: C, choice: Choice) => void;
  };
  onDefault: (control: C, allowed: boolean) => void;
}) {
  return controls.map(({ control, label, detail }) =>
    patron ? (
      <PickRow
        key={control}
        label={label}
        sub={detail}
        value={patron.choice(control)}
        disabled={disabled}
        onChange={(e) => patron.onChoose(control, e.target.value as Choice)}
      >
        <option value="default">{patron.followLabel(defaults[control])}</option>
        <option value="on">Yes</option>
        <option value="off">No</option>
      </PickRow>
    ) : (
      <SwitchRow
        key={control}
        label={label}
        sub={detail}
        checked={defaults[control]}
        disabled={disabled}
        onChange={(allowed) => onDefault(control, allowed)}
      />
    ),
  );
}
