/**
 * Asking for a fill: giving each storage destination the stored books it
 * lacks, copied from another destination. It only ever starts when someone
 * asks for it.
 *
 * @module
 */
import { ApiError, isApiError, triggerFill } from "@/lib/api";

/** What is asked before a fill, since it can move the whole library. */
export const FILL_QUESTION =
  "Copy stored books to every destination that lacks them?\n\n" +
  "They are copied from the destinations that have them. Nothing is downloaded from a store, " +
  "nothing is overwritten, and each destination gets only the books its filter takes.\n\n" +
  "For a large library this can take hours, and use a lot of storage and upload. " +
  "An Administrator who may not scan and acquire library-wide copies only the books of their " +
  "own store accounts.";

/**
 * Asks for a fill, once the reader says yes to {@link FILL_QUESTION}.
 *
 * @param confirm - Asks the question (defaults to the browser's dialog).
 * @returns What came of it, in a sentence, or `null` when the reader said no.
 * @throws ApiError when the server refuses it, with words for the page.
 */
export async function askForFill(
  confirm: (question: string) => boolean = (question) => window.confirm(question),
): Promise<string | null> {
  if (!confirm(FILL_QUESTION)) return null;
  try {
    const ack = await triggerFill();
    return ack.error === "conflict"
      ? "Stored books are already being copied to the destinations missing them."
      : "Copying stored books to the destinations missing them.";
  } catch (err) {
    // Only for an Administrator kept to their own store accounts who has
    // none; the server's own words are about acquiring.
    if (isApiError(err) && err.code === "nothing_to_fill") {
      throw new ApiError(
        err.status,
        "You can copy only the books of your own store accounts, and none is linked to you.",
        { code: err.code },
      );
    }
    throw err;
  }
}
