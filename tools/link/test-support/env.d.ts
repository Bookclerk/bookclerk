// The bindings the tests' `env` from cloudflare:test carries: wrangler.toml's.

declare namespace Cloudflare {
  interface Env {
    /** The session objects. */
    readonly SESSIONS: DurableObjectNamespace<import("../session.ts").LinkSession>;
  }
}
