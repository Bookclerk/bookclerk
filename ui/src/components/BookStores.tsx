import { ExternalLink } from "lucide-react";
import { StoreLogo } from "@/components/StoreLogo";
import type { PurchaseHint } from "@/lib/api";
import type { StoreLink } from "@/lib/bookDetail";
import { formatPurchasePrices, offerTerms, storeLabel } from "@/lib/catalogTitle";

/** Classes of a store's button. */
const STORE =
  "inline-flex min-h-11 items-center gap-2.5 rounded-lg bg-card py-1.5 pl-2 pr-3.5 font-semibold shadow-sm ring-1 ring-ink/10";

/**
 * The stores a book is at, each by its logo and name; one whose page of the
 * book is known opens it.
 *
 * @param props - The stores' ids, and the pages that are known.
 */
export function BookStoreButtons({ stores, links }: { stores: string[]; links: StoreLink[] }) {
  if (stores.length === 0) return null;
  return (
    <ul aria-label="At the stores" className="flex flex-wrap gap-2.5">
      {stores.map((store) => {
        const url = links.find((l) => l.source === store)?.url;
        const name = (
          <>
            <StoreLogo source={store} className="h-8 w-8 rounded-md" />
            {storeLabel(store)}
          </>
        );
        return (
          <li key={store}>
            {url ? (
              <a
                href={url}
                target="_blank"
                rel="noreferrer"
                className={`${STORE} hover:ring-ink/30 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal`}
              >
                {name}
                <ExternalLink className="h-4 w-4 text-ink/70" aria-hidden />
                <span className="sr-only">(opens in a new tab)</span>
              </a>
            ) : (
              <span className={STORE}>{name}</span>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/**
 * What each store asks for a book, with its page there.
 *
 * @param props - The stores' offers, and whether some are still being asked.
 */
export function BookOffers({ offers, busy }: { offers: PurchaseHint[]; busy: boolean }) {
  return (
    <section className="space-y-3" aria-labelledby="book-offers">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3">
        <h2 id="book-offers" className="font-display text-xl font-semibold">
          Where to get it
        </h2>
        <p role="status" className="text-sm text-ink/70">
          {busy ? "Checking stores…" : null}
        </p>
      </div>
      {offers.length === 0 ? (
        busy ? null : (
          <p className="text-ink/70">No verified storefront matches yet.</p>
        )
      ) : (
        <ul className="space-y-2">
          {offers.map((offer) => {
            const price = formatPurchasePrices(offer);
            const { usual, notes } = offerTerms(offer);
            const row = (
              <>
                <StoreLogo source={offer.source} className="h-8 w-8 rounded-md" />
                <span className="min-w-0 flex-1">
                  <span className="block font-semibold">{storeLabel(offer.source)}</span>
                  {offer.title ? (
                    <span className="block truncate text-sm text-ink/70">{offer.title}</span>
                  ) : null}
                </span>
                {price || notes.length > 0 ? (
                  <span className="text-right">
                    {price ? (
                      <span className="block font-semibold tabular-nums text-teal-text">
                        {price}
                        {usual ? (
                          <>
                            <span className="sr-only">, usually </span>
                            <s className="ml-1.5 font-normal text-ink/70">{usual}</s>
                          </>
                        ) : null}
                      </span>
                    ) : null}
                    {notes.map((note) => (
                      <span key={note} className="block text-sm text-ink/70">
                        {note}
                      </span>
                    ))}
                  </span>
                ) : null}
              </>
            );
            const look =
              "flex min-h-14 items-center gap-3 rounded-xl bg-card px-3 py-2 shadow-sm ring-1 ring-ink/10";
            return (
              <li key={`${offer.source}-${offer.product_id}`}>
                {offer.url ? (
                  <a
                    href={offer.url}
                    target="_blank"
                    rel="noreferrer"
                    className={`${look} hover:ring-ink/30 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal`}
                  >
                    {row}
                    <ExternalLink className="h-4 w-4 shrink-0 text-ink/70" aria-hidden />
                    <span className="sr-only">(opens in a new tab)</span>
                  </a>
                ) : (
                  <div className={look}>{row}</div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
