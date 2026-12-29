# ADR: Store prices are kept, with their history

- **Status:** Accepted (2026-12-27). Implemented: the contract, the
  first-party storefronts, storage, history and the book page. Watching
  wishes for sales, sharing prices through the global catalog, credit
  balances and buying build on it and come later.
- **Date:** 2026-12-27
- **Related:** [Library data model](library-data-model.md),
  [Global catalog](global-catalog.md),
  [Notifications](notifications.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

Bookclerk asked the stores for a price each time someone looked at a book
and forgot the answer ten minutes later. Only the background job that fills
Discover stored prices, and only the newest one. So:

- a page of cards asked every store again, on every device and after every
  restart;
- nothing could say whether a price is good, or that it dropped;
- a sale was a lower number like any other, as the usual price and the
  sale's end were not in the contract;
- stores that sell memberships price a book in **credits** as well as in
  money, and the credit price was dropped;
- amounts were taken as hundredths of every currency, which made yen a
  hundred times too large.

## Decision

1. **An offer says more than a price.** `CatalogHit` and `PurchaseHint`
   carry a regular price (what a public sale lowers), a member price, the
   time the sale ends, a price in whole credits, and whether the store takes credits for
   the book. Each may be absent, and a plugin that never sets them keeps
   working. The host drops what makes no sense, such as a regular price at
   or below the price.

2. **Money is in the currency's own minor units.** Cents for the dollar,
   whole yen, thousandths for a few dinars. Prices are kept in the currency
   and marketplace the store quoted them in, and never converted: a
   converted price is one nobody can pay.

3. **A member price and a sale are different things.** The `non_member`
   offer is what anyone pays now, and carries the sale and the credits. The
   `member` offer is what a member pays. A store that names a lower price
   of a kind the plugin does not know counts as a member price, so nobody
   is shown a price they may not get.

4. **Every quoted price is stored.** A live lookup writes to the shared
   listing pool after it has answered, as the background job always did.
   Only products the pool already lists are written, since nothing else
   says which book a bare price is for. A store that finishes a lookup of
   its own product and no longer names it has stopped selling it, so the
   stored price is dropped and the history stays.

5. **Stored prices answer first.** A stored price younger than 6 hours
   answers for its store on a page of cards, and one younger than an hour
   when a single book is looked at. An older one, up to a day, is shown when
   the store does not answer in time. A price whose sale has ended, or
   that the store left out of a newer quote, is not shown at all. A price
   the store named only for members is shown only to them.

6. **History is one row per unchanged stretch.** `listing_price_history`
   holds when a price was first and last seen. An unchanged price moves the
   last-seen time, at most once an hour, and that of a member price named in
   the same quote with it; a change starts a row. So does a member price
   that comes back after a quote without one, such as a public sale, also
   when it is the same as before. Everyone's unchanged price starts a row
   too when the store begins or stops naming a member price beside it, so a
   member sees what they were asked at each time. A quote older than the
   current price adds nothing. A year of daily lookups at one price is one
   row. A stretch is kept for two years after it was last seen, and goes
   with its listing.

7. **What a patron may see decides what they are told.** The history
   answers nothing to a patron who may not see prices, and shows member
   prices only at stores where they have an account. There it also shows
   everyone's price for the times without a member price, such as a public
   sale.

## Consequences

- A page of cards seen recently by anyone in the library asks no store,
  also after a restart.
- A price can be up to 6 hours old on a card, and an hour old on a book's
  page. Opening the book asks again.
- History starts when a library first sees a price. A new library's charts
  are empty until its prices change or two weeks pass.
- A gap between two stretches is a time nobody looked. The chart holds the
  earlier price until the next one was seen.
- Reading a store's sale is guest code, so each reader has a fuzz target
  that checks the price it reads against the store's answer.
