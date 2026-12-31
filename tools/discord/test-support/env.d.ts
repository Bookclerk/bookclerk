// The bindings the tests' `env` from cloudflare:test carries: wrangler.toml's
// and the ones vitest.config.ts adds.

declare namespace Cloudflare {
  interface Env extends Omit<import("../env.ts").Env, "ROUTING"> {
    /** The routing database. */
    readonly ROUTING: D1Database;
    /** The text of every file in migrations/, in order. */
    readonly ROUTING_SCHEMA: string;
  }
}
