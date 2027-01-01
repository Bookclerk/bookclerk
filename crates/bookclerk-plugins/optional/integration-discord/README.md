# Discord integration

A `remoteLibrary` plugin (id `discord`) that connects a library to the
Bookclerk bot on Discord. The hosted half, which talks to Discord, is the
Worker in [`tools/discord`](../../../../tools/discord/README.md). The design
is in the [Discord bot ADR](../../../../docs/adr/discord-bot.md), and setup in
[Integrations](../../../../docs/server/integrations.md#discord).

| File | What it does |
| --- | --- |
| `src/index.ts` | The entrypoints: hands each trigger its bindings |
| `src/guest.ts` | What each trigger does |
| `src/connection.ts` | Registers the library once, and keeps one WebSocket open |
| `src/frames.ts` | The protocol with the Worker, and the sans-IO parser for its messages |
| `src/answers.ts` | Answers questions from Discord through the host's bindings |
| `src/selections.ts` | Seals private book selections for one linked reader for 15 minutes |
| `src/posts.ts` | Gathers new books into one post per server |
| `src/store.ts` | The `DISCORD_STATE` database |
| `src/settings.ts` | The settings |

## How it works

- The host holds the socket and sends its heartbeat, so the plugin sleeps
  between messages. When the socket closes, the plugin opens another at once,
  and tries again every 15 minutes after that.
- The library registers itself on the first connection. It makes its own
  secret, sends only the hash, and keeps the secret in `DISCORD_STATE`. When
  the Worker no longer knows the library, it registers again, and its links
  and servers have to be connected again.
- Each question names a Discord id. The plugin asks the host which patron
  that is, every time, and looks books up as that patron. It checks the
  link again before replying. Search enriches the first three rows with
  bounded descriptions and known formats when the library responds quickly.
  For `/book private:true` the bot requests `withAccess: true`. Only the
  top result can include a full description and a library link, and only
  after a fresh read confirms the same visible holding. Older bots and
  public lookups receive previews.
  A detail selection opens only for that linked patron and reads the book
  again. For a personal recommendation the plugin reads the shelves again,
  verifies that the original listing is still present and checks for a
  holding before requesting audiobook prices. The control follows the
  edition if the list changes order. A changed or missing listing expires.
  The plugin stores no search history or results.
- **Check pricing** and private book details use the account of the reader
  who selects the book. If the reader already has it, the reply links to
  their copy. Otherwise an exact audiobook match can link to its Discover
  page in Bookclerk. Both links require a public HTTPS address, public DNS
  and sign-in. Without a public address the reader can still see their
  holding or prices. Shared results contain neither link.
- For a selected audiobook, a private answer can include separate public
  and member prices, with observation times when known. An active store
  account linked to the reader is required for a member quote. The compact
  price uses the lowest eligible amount in the first quote's currency.
  The full list keeps store links and prices in each original currency.
  A held work has no purchase offers. The guest waits five seconds for
  prices, then asks for the match without them.
- For a private match, the library can send the reader's taste score and
  up to six radar axes comparing their taste with the selected book.
  The plugin asks for these even if prices time out. It checks a held book
  against the reader's taste without requesting store offers. A missing
  score leaves out the chart. Public results and club taste checks never
  request or receive the reader's radar.
- **Add to wishlist** is available on private details of a book the reader
  does not have when the edition has an ASIN or ISBN. The operator must
  approve both `discover.matches:read` to check holdings and
  `activity.wishlist:write` to save wishes. The button expires after 15 minutes.
  The plugin checks the reader's link and holdings again before it saves
  the wish. Tapping twice keeps one wish. The library's normal wishlist
  visibility and sync apply. The action makes no purchase.
- An acquired book is noted, and every 15 minutes the noted books become one
  post per connected server. A post is sent until the Worker confirms it, for
  at most a day. The posts that wait longest for a try go first.
- A new link or server that the Worker did not hear of in time is taken back,
  so both sides agree.
- A cover's address is sent only when it is on one of the image servers the
  Worker shows covers from.
- For a book club the plugin says how books go with a linked patron's taste in
  one word each: likely (80% or more), unlikely (below 40%), neutral or unknown.
  The match itself, the price and whether the library has the book are sent only
  when the patron asks about a book themselves.
- Nothing someone typed is logged.

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/integration-discord
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
cargo build -p bookclerk-db-testkit
BOOKCLERK_DB_TESTKIT=../../../../target/debug/bookclerk-db-testkit npm test
```

The tests read everything the plugin sends with the Worker's own parsers.
`FUZZ_SEED` and `FUZZ_ITERATIONS` pick another fuzzing run.

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
