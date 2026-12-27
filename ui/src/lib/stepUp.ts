/**
 * Why an Owner's operator sign-in through an identity provider was refused,
 * as the callback names it in `/settings?sso_error=…`: the provider came back
 * for another account, or did not show that the Owner just signed in there.
 */
export type StepUpProblem = "mismatch" | "reauth";

/** What Settings says about each {@link StepUpProblem}. */
export const STEP_UP_PROBLEMS: Record<StepUpProblem, string> = {
  mismatch: "The identity provider account did not match this user.",
  reauth:
    "Operator access was not turned on: the identity provider did not confirm that you just signed in. Use a passkey or your password instead.",
};

/**
 * Reads the refusal from an address.
 *
 * @param search - The address's query string (`window.location.search`).
 * @returns The problem, or `null` when the address names none of them.
 */
export function readStepUpProblem(search: string): StepUpProblem | null {
  const code = new URLSearchParams(search).get("sso_error");
  return code === "mismatch" || code === "reauth" ? code : null;
}
