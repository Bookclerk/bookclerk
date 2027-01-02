/** Help, library setup, new arrivals and the life of a book club, rendered offline. */
import { MAX_NOMINATIONS, MAX_POLL, type Nomination } from "../clubs.ts";
import { DEFAULT_POLL_DAYS } from "../interactions.ts";
import {
  addBotMessage,
  addedMessage,
  clearMessage,
  CLUB_TEXT,
  confirmMessage,
  EPHEMERAL,
  helpMessage,
  librariesMessage,
  linkedMessage,
  message,
  nominatedMessage,
  nominationsMessage,
  pickedMessage,
  pickMessage,
  picksMessage,
  pollMessage,
  refusedMessage,
  TEXT,
  voteMessage,
  withdrawnMessage,
  type Message,
} from "../render.ts";
import type { Sample } from "./gallery-sample.ts";

/** Edits inherit the original audience even when the rendered reply has no private flag. */
function sample(command: string, variant: string, hidden: boolean, reply: Message): Sample {
  return { id: command + "-" + variant, command, private: hidden, reply };
}

/** The bot shares only the initial guide or invitation with the channel. */
function sharedGuide(page: Message): Message {
  return { ...page, flags: page.flags & ~EPHEMERAL };
}

/** The browse menu opens subsequent topics privately. Include the no-embeds path too. */
function guides(): readonly Sample[] {
  const topics = ["books", "podcasts", "account", "club", "server"] as const;
  const invite = addBotMessage("123456789012345678");
  return [
    sample("help", "books", false, sharedGuide(helpMessage())),
    sample("help", "books-plain", false, sharedGuide(helpMessage("books", false))),
    ...topics.flatMap((topic) => {
      const variant = topic === "books" ? "books-private" : topic;
      return [
        sample("help", variant, true, helpMessage(topic)),
        sample("help", variant + "-plain", true, helpMessage(topic, false)),
      ];
    }),
    sample("addbot", "invite", false, sharedGuide(invite)),
    sample("addbot", "private", true, invite),
  ];
}

/** Inert base64url value the same size as the digest in a confirmation button. */
const CODE_HASH = "A".repeat(43);
const LIBRARY = "Portside Audio";

/** Confirmation edits, link changes, privacy choices and server pairing. */
function accounts(): readonly Sample[] {
  const libraries = [{ name: LIBRARY }, { name: "Lighthouse Library" }];
  return [
    sample("link", "confirm", true, confirmMessage("patron", LIBRARY, CODE_HASH)),
    sample("link", "connected", true, linkedMessage("patron", LIBRARY)),
    sample("link", "expired", true, refusedMessage("expired")),
    sample("link", "denied", true, refusedMessage("not_allowed")),
    sample("link", "missing", true, refusedMessage("not_linked")),
    sample("libraries", "linked", true, librariesMessage(libraries)),
    sample("libraries", "empty", true, librariesMessage([])),
    sample("default", "changed", true, librariesMessage(libraries.toReversed())),
    sample("unlink", "choose", true, librariesMessage(libraries)),
    sample("unlink", "remaining", true, librariesMessage(libraries.slice(1))),
    sample("unlink", "last", true, librariesMessage([])),
    sample("taste", "on", true, message(TEXT.tasteOn, EPHEMERAL)),
    sample("taste", "off", true, message(TEXT.tasteOff, EPHEMERAL)),
    sample("forget", "deleted", true, message(TEXT.forgotten, EPHEMERAL)),
    sample("pair", "confirm", true, confirmMessage("server", LIBRARY, CODE_HASH)),
    sample("pair", "connected", true, linkedMessage("server", LIBRARY)),
    sample("pair", "failed", true, refusedMessage("failed")),
    sample("unpair", "disconnected", true, message(TEXT.unpaired, EPHEMERAL)),
    sample("unpair", "missing", true, message(TEXT.notPaired, EPHEMERAL)),
  ];
}

/** Paired channel posts can arrive with only a title or with full audiobook metadata. */
function announcements(): readonly Sample[] {
  const audio = {
    title: "The Harbor of Lost Stars",
    authors: ["Nia Mercer"],
    narrators: ["Robin Chen", "Talia Wren"],
    series: "The Tide Atlas #1",
    minutes: 758,
    cover: "https://covers.openlibrary.org/b/id/8185003-L.jpg",
  };
  const sparse = { title: "The Ferry Ledger", authors: [] };
  const batch = [audio, { title: "The Ninth Signal", authors: ["Tariq Noor"] }, sparse];
  return [
    sample("announcement", "audio", false, addedMessage(LIBRARY, { books: [audio], more: 0 })),
    sample("announcement", "sparse", false, addedMessage(LIBRARY, { books: [sparse], more: 0 })),
    sample("announcement", "batch", false, addedMessage(LIBRARY, { books: batch, more: 4 })),
  ];
}

/** More than ten nominees require a shortlist. More than fifteen picks shorten the archive. */
const BOOKS: readonly Nomination[] = (
  [
    ["The Harbor of Lost Stars", "Nia Mercer"],
    ["Salt on the Solar Wind", "Inés Flores"],
    ["The Ninth Signal", "Tariq Noor"],
    ["A Pocket Full of Planets", "Juno Okafor"],
    ["The Ship at the End of the Pier", "Marin Lee"],
    ["The Compass at the Bottom of the Sea of Tranquility", "Maya Hsu"],
    ["The Last Lighthouse", "Talia Wren"],
    ["A Voyage Under Glass", "Ben Davis"],
    ["Night Passage", "Ama Bell"],
    ["The Wind Collectors", "Aster Cole"],
    ["The Brass Horizon", "Nia Mercer"],
    ["The Orchard in Orbit", "Ravi Hart"],
    ["Bright Water", "Maya Hsu"],
    ["The Road to Meridian", "Mara Wells"],
    ["The Ferry Ledger", ""],
    ["A Pilot’s Almanac", "Clara Bell"],
  ] as const
).map(([title, authors], index) => ({ id: index + 1, title, authors }));

/** Keep the same ballot order through the open poll, tie and final result. */
function club(): readonly Sample[] {
  const ballot = BOOKS.slice(0, 4);
  const open = { voting: false, nominations: ballot, waiting: [] };
  const voting = { voting: true, nominations: ballot, waiting: BOOKS.slice(ballot.length) };
  const history = BOOKS.map(({ title, authors }, i) => ({
    title,
    authors,
    pickedAt: Date.UTC(2026, 11 - i, 8, 12),
  }));
  const days = DEFAULT_POLL_DAYS;
  return [
    sample("nominate", "first", false, nominatedMessage(ballot[0]!, 1)),
    sample("nominate", "added", false, nominatedMessage(ballot[1]!, 2)),
    sample("nominate", "returning", false, nominatedMessage(ballot[2]!, 3, history[2]!.pickedAt)),
    sample("nominate", "receipt", true, message(CLUB_TEXT.saved)),
    sample("nominate", "duplicate", true, message(CLUB_TEXT.again, EPHEMERAL)),
    sample("withdraw", "removed", false, withdrawnMessage(ballot[3]!)),
    sample("withdraw", "denied", true, message(CLUB_TEXT.notYours, EPHEMERAL)),
    sample("nominations", "empty", true, nominationsMessage({ ...open, nominations: [] })),
    sample("nominations", "open", false, nominationsMessage(open)),
    sample("nominations", "private", true, nominationsMessage(open, true)),
    sample("nominations", "voting", false, nominationsMessage(voting)),
    sample(
      "nominations",
      "long",
      false,
      nominationsMessage({
        ...open,
        nominations: BOOKS.flatMap(({ title, authors }, index) =>
          ["North", "South"].map((voyage, i) => ({
            id: index * 2 + i + 1,
            title:
              title +
              " · The " +
              voyage +
              " Passage and Other Stories from the Twelve Moons of the Inland Sea",
            authors,
          })),
        ).slice(0, MAX_NOMINATIONS),
      }),
    ),
    sample("vote", "too-few", true, message(CLUB_TEXT.tooFew, EPHEMERAL)),
    sample("vote", "shortlist", true, voteMessage(BOOKS, days)),
    sample("vote", "poll", false, pollMessage(ballot, days)),
    sample("vote", "full-poll", false, pollMessage(BOOKS.slice(0, MAX_POLL), days)),
    sample("pick", "no-tally", true, pickMessage(ballot)),
    sample("pick", "no-votes", true, pickMessage(ballot, { votes: [0, 0, 0, 0], final: false })),
    sample("pick", "leader", true, pickMessage(ballot, { votes: [0, 1, 0, 0], final: false })),
    sample("pick", "tie", true, pickMessage(ballot, { votes: [5, 5, 2, 1], final: false })),
    sample("pick", "final", true, pickMessage(ballot, { votes: [7, 6, 3, 1], final: true })),
    sample("pick", "winner", false, pickedMessage(history[0]!)),
    sample("picks", "empty", true, picksMessage([])),
    sample("picks", "recent", false, picksMessage(history.slice(0, 4))),
    sample("picks", "private", true, picksMessage(history.slice(0, 4), true)),
    sample("picks", "archive", false, picksMessage(history)),
    sample("clearclub", "confirm", true, clearMessage()),
    sample("clearclub", "cancelled", true, message(TEXT.cancelled)),
    sample("clearclub", "deleted", true, message(CLUB_TEXT.cleared)),
  ];
}

/** All community responses use the same production builders as the Discord Worker. */
export function communitySamples(): readonly Sample[] {
  return [...guides(), ...accounts(), ...announcements(), ...club()];
}
