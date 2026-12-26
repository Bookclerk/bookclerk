# Discord bot

The `bookclerk-discord` Worker is the hosted half of Bookclerk's Discord
bot. Discord posts commands to it, and each library's Discord plugin holds a
WebSocket open to it, so a library needs no public address. The design is in
the [Discord bot ADR](../../docs/adr/discord-bot.md).

> [!NOTE]
> Nothing here is deployed yet and no Discord application is registered, so
> the [plugin](../../crates/bookclerk-plugins/optional/integration-discord/README.md)
> has nothing to connect to. A deploy workflow is added once the application
> exists and the deployment is approved.

## What is here

| File | What it does |
| --- | --- |
| `worker.ts` | Routes, registration, sign-in, and the daily clean-up |
| `library-key.ts` | A library's id, secret and registration. Knows nothing about Discord |
| `signature.ts` | Checks Discord's Ed25519 signature and its age |
| `interactions.ts` | Sans-IO parser for commands and buttons |
| `bot.ts` | What each command and button does |
| `commands.ts` | The slash commands as Discord takes them |
| `frames.ts` | The protocol with libraries, and the sans-IO parser for their messages |
| `library.ts` | The Durable Object that holds one library's sockets and waiting questions |
| `routing.ts`, `migrations/` | The D1 database: libraries, links, pairings and codes |
| `render.ts` | Every message the bot writes, and the escaping of outside text |
| `discord.ts` | The calls to Discord's API |

## Routes

| Route | Who calls it | What it does |
| --- | --- | --- |
| `POST /v1/interactions` | Discord | A signed command or button |
| `POST /v1/libraries` | A library | Registers with `{"name", "secretHash"}` and gets `{"id"}` |
| `DELETE /v1/libraries` | A library | Deletes itself with its links, pairings and codes |
| `GET /v1/connect` | A library | Opens the WebSocket, subprotocol `bookclerk-discord.v1` |
| `GET /robots.txt` | Crawlers | Disallows everything |

A library signs in with `Authorization: Bearer <id>.<secret>`. The secret is
32 random bytes as base64url, and `secretHash` is the SHA-256 of that text,
as base64url.

## The protocol

Messages are JSON text of at most 16 KiB. A library's heartbeat is exactly
`{"type":"ping"}`, answered with `{"type":"pong"}` without waking anything.

| From the library | What it means | Answered with |
| --- | --- | --- |
| `hello` | The library's current `name` | Nothing |
| `code` | Registers the `hash` of a linking code for a `patron` or a `server` | `done` or `refused` |
| `answer` | Answers the question with this `nonce` | Nothing, or `late` when it came after 20 seconds |
| `unlink`, `unpair` | The library ended a link or a pairing | `done` or `refused` |
| `added` | Posts recently added books in a paired server | `done` or `refused` |

| From the Worker | What it means |
| --- | --- |
| `ask` | A `question` from a Discord `user`: `search`, `recommend`, `link` or `pair` |
| `unlinked`, `unpaired` | Someone ended it in Discord. Kept for a library that is offline |
| `unreadable` | A message was not understood |

An `added` message can be sent again with the same `id`, also hours later: it
is posted once. Each book has a `title` and `authors`, and may have
`narrators`, a `series`, its `minutes` and the address of its `cover`. A cover
is shown only from the image servers in `COVER_HOSTS`.

## Develop

```sh
npm ci
npm run typecheck
npm run lint
npm test            # Vitest in the Workers runtime, fuzzing included
npm run coverage    # the same, with V8 coverage under coverage/
```

The tests run a stand-in for Discord and a stand-in for a library over a
real WebSocket. They reach no other host.

## Before it can be deployed

1. Read Discord's Developer Policy and terms, then register the application.
   Its public key and id become the `DISCORD_PUBLIC_KEY` and
   `DISCORD_APPLICATION_ID` variables, and its bot token the
   `DISCORD_BOT_TOKEN` secret.
2. Create the D1 database, put its id in `wrangler.toml` and apply
   `migrations/`.
3. Turn on both ways to install the application, to a server and to a
   person's own account. The server install asks for View Channel, Send
   Messages and Embed Links. Then register `COMMANDS` (`commands.ts`) with
   Discord's bulk overwrite call.
4. Deploy, then set the interactions endpoint in Discord's developer portal
   to `/v1/interactions`. Discord checks it with good and bad signatures.
5. Publish a privacy text and terms, which Discord asks for when a bot is
   verified.
