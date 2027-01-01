// A channel view of a public catalog work. Account data is resolved only
// when a reader chooses the private action on their own interaction.
import { PANEL } from "./discovery-layout.ts";
import { isWorkId } from "./interactions.ts";
import { detailMessage, type Recommended } from "./render-books.ts";
import { message, type ActionRow, type Message } from "./render-parts.ts";

/**
 * Show one work with its public stores, without any library or reader state.
 *
 * @param entry - The top-ranked public result and its optional catalog metadata.
 * @param cards - Whether Discord permits embeds in this channel.
 * @returns A public work card with one action for a fresh private lookup.
 */
export function publicBook({ book, details }: Recommended, cards: boolean): Message {
  if (!isWorkId(book.work)) return message("I couldn't identify that book in the catalog.");
  // Prices with membership information belong in the private response only.
  const entry = {
    book,
    details: details?.offers
      ? { ...details, offers: details.offers.filter((offer) => !("audience" in offer)) }
      : details,
  };
  const detail = detailMessage(entry);
  const access: ActionRow = {
    type: 1,
    components: [
      { type: 2, style: 1, label: "My access & prices", custom_id: "details:" + book.work },
    ],
  };
  // Keep only storefront rows. A sparse detail's private search shortcut
  // would compete with the primary action and expose an unrelated form.
  const stores = detail.components.filter((row) =>
    row.components.every((button) => "url" in button),
  );
  return {
    ...detail,
    ...(cards ? {} : { [PANEL]: detailMessage(entry, false).content }),
    components: [access, ...stores],
  };
}
