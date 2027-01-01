// A shared library title has no catalog ID. Never put a patron's private
// selection token on it. Only re-resolve the visible title when someone taps.
import { sha256 } from "./library-key.ts";

/** Compare full title and credit despite capitalization, accents and punctuation. */
function words(text: string) {
  return (
    text
      .normalize("NFKD")
      .toLowerCase()
      .replaceAll(/\p{M}/gu, "")
      .match(/[\p{L}\p{N}]+/gu)
      ?.join(" ") ?? ""
  );
}

/**
 * Public title prefix and a checksum of the complete title and credit.
 * A truncated or ambiguous search hit cannot silently substitute another
 * author. The digest carries no account information and grants no access.
 *
 * @param title - The title shown on the card.
 * @param authors - Its joined byline.
 * @returns Up to 94 UTF-16 units, reserving six for the button prefix.
 */
export async function priceKey(title: string, authors: string): Promise<string | undefined> {
  const name = words(title);
  const credit = words(authors);
  if (!name || !credit) return undefined;
  const hash = await sha256(name + "\n" + credit);
  const prefix = name
    .slice(0, 77)
    .replace(/[\ud800-\udbff]$/, "")
    .trim();
  return hash.slice(0, 16) + ":" + prefix;
}
