import { useId } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { StepUpMethod } from "@/lib/join";
import { passkeysSupported } from "@/lib/webauthn";

/** Props for {@link BranchConfirmFields}. */
export interface BranchConfirmFieldsProps {
  /** How the user can confirm; empty when they must set up a second factor first. */
  confirmBy: StepUpMethod[];
  /** The authenticator code typed so far. */
  code: string;
  onCode: (code: string) => void;
  /** True while a request runs. */
  busy: boolean;
}

/**
 * Asks an Owner or Administrator to confirm letting a branch in, whose work covers every patron:
 * what to do, and the authenticator code when they have one.
 */
export function BranchConfirmFields({ confirmBy, code, onCode, busy }: BranchConfirmFieldsProps) {
  const codeId = useId();
  const canTotp = confirmBy.includes("totp");
  const canPasskey = confirmBy.includes("passkey") && passkeysSupported();
  return (
    <div className="space-y-2 text-sm text-ink/75">
      <p className="font-medium text-ink">
        {confirmBy.length === 0
          ? "Set up an authenticator app or a passkey on your account first, then start again."
          : canTotp || canPasskey
            ? "Confirm it's you to continue."
            : "Confirm with your passkey: open this page in a browser that supports passkeys."}
      </p>
      {canTotp ? (
        <div className="space-y-1">
          <label className="block text-sm font-medium text-ink" htmlFor={codeId}>
            Authenticator code
          </label>
          <Input
            id={codeId}
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={8}
            value={code}
            onChange={(e) => onCode(e.target.value)}
            disabled={busy}
          />
        </div>
      ) : null}
    </div>
  );
}

/** Props for {@link BranchConfirmButtons}. */
export interface BranchConfirmButtonsProps {
  /** How the user can confirm; `null` when nothing is asked. */
  confirmBy: StepUpMethod[] | null;
  /** The authenticator code typed so far. */
  code: string;
  /** True when the action can't be taken now. */
  disabled: boolean;
  /** What the button does. */
  label: string;
  /** Takes the action, confirmed with `method` when one is asked for. */
  onConfirm: (method?: StepUpMethod) => void;
}

/** The action's button: one for each way the user can confirm it, or a plain one. */
export function BranchConfirmButtons({
  confirmBy,
  code,
  disabled,
  label,
  onConfirm,
}: BranchConfirmButtonsProps) {
  if (!confirmBy) {
    return (
      <Button type="button" disabled={disabled} onClick={() => onConfirm()}>
        {label}
      </Button>
    );
  }
  const canTotp = confirmBy.includes("totp");
  return (
    <>
      {canTotp ? (
        <Button type="button" disabled={disabled || !code.trim()} onClick={() => onConfirm("totp")}>
          {label}
        </Button>
      ) : null}
      {confirmBy.includes("passkey") && passkeysSupported() ? (
        <Button
          type="button"
          variant={canTotp ? "secondary" : "primary"}
          disabled={disabled}
          onClick={() => onConfirm("passkey")}
        >
          {label} with a passkey
        </Button>
      ) : null}
    </>
  );
}
