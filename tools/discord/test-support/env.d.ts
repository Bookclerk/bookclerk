// The bindings the tests' `env` from cloudflare:test carries: wrangler.toml's
// and the ones vitest.config.ts adds.

declare namespace Cloudflare {
  interface Env extends Omit<import("../env.ts").Env, "ROUTING"> {
    /** The routing database. */
    readonly ROUTING: D1Database;
    /** The text of migrations/0001_routing.sql. */
    readonly ROUTING_SCHEMA: string;
  }
}
