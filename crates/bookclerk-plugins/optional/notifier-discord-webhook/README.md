# Discord webhook notifier

A `notifier` plugin (id `discord_webhook`) that posts Bookclerk's
notifications to Discord through a webhook link. It needs no bot, no hosted
service and no account linking. It runs in `workerd` and only ever posts to
`discord.com`.

- A **channel** posts to the `webhook_url` setting, which an administrator
  pastes.
- A **personal** destination posts to the patron's own `webhook_url`, once an
  administrator offers the plugin to patrons. The patron sees only the last
  four digits of the webhook's id.
- Both links are secrets, because each holds a token: anyone who has one can
  post there.
- `send` makes one `POST` with one embed, and waits for Discord to say the
  message is stored. `429` is retried after the wait Discord asks for; `408`,
  `5xx` and network failures are retried; anything else fails.
- Text from outside is escaped, so a title cannot format, link or mention
  anyone, and the message pings nobody.
- `validateDestination` and `health` check a link without a request.
- Nothing is logged, and no error quotes the link.

Setup is in
[Notifications](../../../../docs/server/notifications.md#the-discord-webhook-notifier).

## Develop

`src/` is the source and `modules/` is what ships; `npm run build`
regenerates `modules/`, and CI fails when the committed copy differs.

```sh
cd packages/plugin-sdk && npm ci && npm run build
cd ../../crates/bookclerk-plugins/optional/notifier-discord-webhook
npm ci
npx bookclerk-plugin types .   # after editing plugin.toml
npm run typecheck
npm run build
npm test
```

See [Dynamic plugins](../../../../docs/plugins/README.md#first-party-plugins).
