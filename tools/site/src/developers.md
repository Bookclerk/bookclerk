# Build the part you wish existed

Bookclerk is made of plugins. If a store, a service or an idea is missing, you can add it, and every reader who installs your plugin gets it too.

- [Read the plugin docs]({{origin}}/docs/plugins)
- [View on GitHub]({{repo}})

## What you can build

- **A bookstore.** Bring the books people own there into their library, and add its catalog, prices and samples to search and suggestions.
- **A place to keep books.** Save finished books to another kind of storage, from a home server to a cloud provider.
- **Better book details.** Supply covers, series, descriptions and genres from a source you trust.
- **Alerts and automations.** React when a book arrives, or run on a schedule. Send a message, start a job or update another service.
- **Links to other apps.** Keep a player, a reading tracker or a chat community in step with the library.
- **Models that run at home.** Add a model for suggestions or transcripts that runs on the reader's own hardware.

## Why build it here

- **The same tools we use.** Every store and service that comes with Bookclerk is a plugin, built on the interface you get.
- **Familiar if you know Workers.** Plugins are written in TypeScript, Python or Rust in the style of Cloudflare Workers: events, jobs, schedules and a database of your own.
- **Trust you don't have to earn twice.** Each plugin runs in its own sandbox and reaches only what it declares. Readers see that list and approve it before your plugin runs.
- **Yours to license.** The SDKs are MIT or Apache 2.0. Your plugin can be open or closed, free or paid.

## A plugin is a small class

This one is told each time a book arrives in the library. The file beside it, `plugin.toml`, names the plugin and the access it needs.

```ts
import {
  BookclerkEntrypoint,
  type EventBatch,
} from "@bookclerk/plugin-sdk/workerd";

export default class extends BookclerkEntrypoint {
  async event(batch: EventBatch) {
    for (const message of batch.messages) {
      // A book arrived: send a message,
      // update a tracker or start a job.
      message.ack();
    }
  }
}
```

## Start from an example

Copy one of the [example plugins]({{repo}}/tree/main/examples), change it, and run it in your own library. The [plugin docs]({{origin}}/docs/plugins) cover every kind of plugin, and each language has [its own guide]({{origin}}/docs/plugins/sdk).

```sh
git clone {{repo}}
cd bookclerk

# run Bookclerk with the example plugins
cargo dev --examples

# check your own plugin, then run its tests
cargo plugin -- check ./my-plugin
cargo plugin -- test ./my-plugin
```

Not everything needs to be a plugin. The web app runs on a documented [HTTP API]({{origin}}/docs/server/api), and phone apps made for Audiobookshelf can already play from a Bookclerk library.

## Where things stand

{{#prerelease}}Bookclerk has no stable release yet, and the plugin interface can still change before the first one. The SDKs are not in the npm, PyPI or crates.io registries yet, so you work from a copy of the repository, and there is no public directory of plugins so far. It also means that what early authors ask for can still shape the interface.

{{/prerelease}}Ask a question, propose an interface or tell us what you are building on [GitHub]({{repo}}/issues).
