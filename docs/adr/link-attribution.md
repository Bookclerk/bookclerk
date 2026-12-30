# ADR: Suggestions are measured by the library itself, with readable links

- **Status:** Accepted; built for book emails and Discover's shelves. Campaigns (scheduled digests) will use the same records.
- **Date:** 2026-12-26
- **Related:** [Notifications](notifications.md),
  [One-click unsubscribe](one-click-unsubscribe.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md),
  [Event delivery model](event-delivery-model.md),
  [Taste evaluation](../internals/taste-evaluation.md#visits)

## Context

Bookclerk suggests books: in emails about new titles a patron follows, on
Discover's shelves, and soon in scheduled digests. Whether a suggestion led
to anything is worth knowing twice over. Administrators want to know if a
kind of mail is read at all, and a patron's own suggestions can get a little
better when the library knows which of them they looked at.

The usual way to learn it is a redirect on a tracking domain, an id for each
person in every link, a hidden image, and an analytics service. Each of
those tells an outside party what someone reads, breaks or hides the
address the patron is about to follow, or counts the machines that open
every link in a message before its reader does.

Three facts about email shape what is possible. A link can be opened by
a scanner or a preview. It can be forwarded. And anybody can write any query
they like. So a request for a link proves nothing about a person.

## Decision

1. **Readable links to ordinary pages.** A link in a book email is the
   page's own address with five UTM parameters: `utm_source=bookclerk`,
   `utm_medium=email`, `utm_campaign` (the kind of message), `utm_id` (the
   run: the ISO week for messages that follow an event) and `utm_content`
   (the place in the message). Everything else in the address stays. There
   is no redirect. The parameters name no patron: everyone a run went to has
   the same `utm_id`. Only pages about a book, a series, an author or a
   narrator are decorated, so no sign-in, invite, recovery, verification or
   unsubscribe address ever is, and only in mail to the patron's own email
   address.
2. **Off until the patron turns it on.** A patron allows visits, their use
   for taste, and open images separately, each off at first and apart from
   which messages they get. Administrators have a switch for visits (on) and
   one for open images (off) for the whole library. Without both, links are
   plain and nothing is recorded. Only the patron can change their own
   choice: an operator acting as them cannot.
3. **The record of what was shown is the authority.** When a message is
   made for a patron who allows visits, the library stores an *exposure*:
   this patron, this campaign, run and place, this page, these books. A
   visit is recorded only when it matches one for the signed-in patron, on
   the same page, within 30 days, and once. A forged, forwarded, altered or
   repeated link matches nothing and changes nothing, and the caller gets
   the same empty answer either way. The books must still be ones the
   patron may see.
4. **A person confirms a visit, not a request.** The web app takes the
   parameters out of the address when it loads, keeps them in the tab for a
   short while so they survive signing in, and reports the visit only when
   the patron is signed in, still on that page, has had it in view for a few
   seconds, and has touched, typed or scrolled. Opening a link does none of
   that. A clerk (a reading or listening app) can do the same with
   `POST /api/me/engagement/visits`.
5. **Shelves attach the context directly.** Discover needs no parameters.
   Opening a book from a shelf reports the shelf and the book, and the
   library accepts it when that patron's own stored shelves show it there.
   Only the kind of shelf is kept.
6. **What followed comes from domain events.** One host consumer
   (`host:engagement`) reads the wish, acquisition, start and finish events
   and counts each for the latest visit to that book in the 30 days before
   it, once for a patron, book and kind. Wishes and listening that came from
   an import, a store sync or another library don't count, since the patron
   didn't act on the suggestion here. A book counts as acquired however it
   came in, uploads included: someone may well buy it elsewhere. Confirmed
   visits and what followed are themselves host events
   (`host:recommendation_visited`, `host:recommendation_converted`), which
   plugins cannot read and the operator's lists of events leave out. The
   first names only the patron whose suggestions may change, the second only
   what happened in which run, because events are kept apart from the
   records a patron can delete.
7. **Taste is a separate question, answered weakly.** With the patron's
   second consent, a visited book is a seed of their taste that counts 0.25
   at most and 1 for all visits together, less than one wish. The weights
   were [measured](../internals/taste-evaluation.md#visits), not picked. A
   book counts once however often it is visited, not at all once a wish, an
   acquisition or listening says more, and only when the message or shelf
   named that one book. Opens, requests and unconfirmed clicks count
   nothing. A suggestion somebody passed over is never evidence against it.
   A book they left out of their taste, hid or rated low is no seed however
   often they visit it, and turning visits off, for one patron or for the
   library, makes the stored tastes old at once.
8. **Exposure is biased, and is treated so.** A visit can only happen to a
   book the library chose to show, so learning from visits alone would
   teach the library its own habits. The cap in decision 7 bounds that, and
   Discover's own variety (rows shared between interests, and the shelves
   that don't follow taste) keeps showing other books. Campaign totals never
   feed ranking.
9. **The open image is optional and says little.** With both switches on, a
   book email carries an image at `/m/<token>.gif`. The token is signed,
   expires after 30 days, and holds the campaign, the run and a random
   number that is stored nowhere beside a patron or a message. The library
   does keep which patrons a run sent an image to, so that it can tell how
   many people an estimate is about, and forgets it when they say no. Every
   request, for a good token or a bad one, gets the same static image,
   uncached, with no cookie and no redirect. The first fetch of each counts;
   the total is labelled an estimate, because mail apps block images or load
   them on their own. A token is checked before the
   library is read and only two loads are counted at a time, so a flood
   costs little; there is no limit by client, since one mail service loads
   the images of many patrons. It never reaches taste. A library without an `https`
   public origin sends the mail without one.
10. **Totals for administrators, and short records.** Administrators see
    totals by campaign run. A run with fewer than three patrons who share
    their visits shows only how many there are, and the open estimate needs
    three patrons who were sent the image. A patron's own records are deleted after 90
    days, or at once when they turn visits off or their account goes. Totals
    name nobody and stay two years. Everything is written as portable SQL-v1
    batches whose rows decide what counts, so two branches handling the same
    visit or event count it once.
11. **Nothing leaves the library.** No analytics service, fingerprint,
    device id, IP address or user agent is stored or sent. The parameters
    are gone from the address before a patron can follow a link to a store,
    and pages send no path in their referrer. Request logs name the image's
    path without its token.
12. **Fuzzing.** The token, query, landing path and decoration are pure
    functions in `bookclerk-library::engagement`, covered by the
    `attribution` fuzz target.

## Consequences

- Patrons who don't opt in, or read their mail and never open the app, are
  invisible to it. Totals are a floor, and the report says who they cover.
- A run that is a week long groups every message of that kind in the week.
  Two messages about one series in one week are one exposure.
- A patron who only scrolls past a page they opened by accident still
  counts. The weight is small because of cases like that.
- Turning visits off takes the patron out of the number of patrons in each
  run, but not their visits out of the totals: those hold no link to them.
- Copies sent to chat or phone notifiers carry plain links, so their visits
  are not counted.
- Rotating the master key voids open images already sent. Nothing else
  depends on it.
