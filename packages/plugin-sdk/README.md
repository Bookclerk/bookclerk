# @bookclerk/plugin-sdk

TypeScript guest SDK for Bookclerk plugins (`api_version = 3`).
Workerd isolates host the author classes. Native guests use Rust `serve` /
`PluginWorker`.

| Import | Runtime |
| --- | --- |
| `@bookclerk/plugin-sdk/workerd` | `BookclerkEntrypoint` + named `*Entrypoint` bases (extend `WorkerEntrypoint`) |
| `@bookclerk/plugin-sdk` | ABI types, codecs, and the same workerd author classes |

Depend on the package (npm / `file:` / workspace); do **not** import a
relative embed path. `bookclerk-workerd` injects
`@bookclerk/plugin-sdk/workerd` into the isolate under that exact module
name.

```json
{
  "dependencies": {
    "@bookclerk/plugin-sdk": "file:../../packages/plugin-sdk"
  }
}
```

```bash
npx bookclerk-plugin check .
npx bookclerk-plugin types .            # writes bookclerk-configuration.d.ts
npx bookclerk-plugin package --out dist/plugins .
npx bookclerk-plugin smoke .            # workerd: download pin, describe + health
```

The guide, with the author model, the triggers, the `env` bindings and the
author tools, is the
[TypeScript plugin SDK](https://bookclerk.app/docs/plugins/sdk/typescript)
page ([`docs/plugins/sdk/typescript/README.md`](../../docs/plugins/sdk/typescript/README.md)
in this repository). The package's reference follows it on the same page.

## Database

A `[[databases]]` binding is D1-shaped (`prepare`, `bind`, `all`, `batch`)
and adds `limits()`, `iterate()` and `chunk()` for staying within the
adapter's caps; a cap that is hit is a `PluginError` with code
`limit_exceeded`. `createTestDatabase()` from `@bookclerk/plugin-sdk/testkit`
serves the same binding to a Node test suite, and `bookclerk-plugin test .`
runs that suite under every capability profile. See
[Working within database limits](https://bookclerk.app/docs/plugins/database-limits)
([`docs/plugins/database-limits.md`](../../docs/plugins/database-limits.md));
`examples/plugins-echo-workerd-ts` in the repository is a worked plugin
with tests.

## Tests

```bash
npm run build
npm run lint
npm run test:tools            # check / fmt fixtures
npm run test:db-value         # DbValue goldens
npm run test:plugin-migrations
npm run test:entrypoints      # event/job translation, env bindings, named dispatch
```

## Isolate embed

`embed/bookclerk_plugin.js` is the SDK as one module, imported in an isolate
as `@bookclerk/plugin-sdk/workerd`. `embed/bookclerk_plugin.min.js` is the same
module minified: `bookclerk-workerd` injects that one into every plugin
isolate, because each isolate keeps its source in memory. Both are
**generated**: `npm run build` compiles `src/` with `tsc` and bundles
`dist/workerd.js` with `scripts/build-embed.mjs` (esbuild; only
`cloudflare:workers` stays external). Edit `src/plugin.ts` and friends, never
the embeds. Only the readable one is committed; CI fails when it is stale, and
`scripts/gen-plugin-abi.py --check` / `scripts/sync-workerd-pin.py --check`
keep its Rust and Python mirrors byte-identical. Release builds make the
minified one; without a current one, a build embeds the readable one. See
[`docs/internals/workerd-bridge.md`](../../docs/internals/workerd-bridge.md) for the wire the
launcher and the embedded adapter speak.
