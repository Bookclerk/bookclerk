// Worker entry points: bind the docs shell that `npm run build` writes to
// the handlers in worker.ts, which stay importable by the tests without a
// build.
//
// There are two, because Workers Cache sits in front of an entry point and
// keeps its answers by path and query (wrangler.toml turns it on for one
// and off for the other):
//
// - the default export is the gateway. It runs for every request, works out
//   which docs version and format the reader wants, and answers redirects,
//   the website's pages and the 404s itself.
// - `CachedPages` renders docs pages, the search index and the sitemaps. The
//   gateway asks it through `ctx.exports` with an address that names the
//   page, its format, the docs commit and the deploy (worker.ts
//   renderAddress), so the cache answers every repeat without running it.
//   Only the gateway can reach it: the site's route goes to the default
//   export.

import { WorkerEntrypoint } from "cloudflare:workers";

import shell from "./generated/docs-shell.json" with { type: "json" };
import { handle, render } from "./worker.ts";
import type { Env } from "./worker.ts";

declare global {
  // The Workers types leave `ctx.exports` empty until a project names its
  // main module.
  namespace Cloudflare {
    /** Names this module, so `ctx.exports` knows its entry points. */
    interface GlobalProps {
      /** The module wrangler.toml's `main` names. */
      mainModule: typeof import("./entry.ts");
    }
  }
}

/** Renders the pages the shared cache keeps; see the file comment. */
export class CachedPages extends WorkerEntrypoint<Env> {
  /**
   * Answers one render request.
   *
   * @param request - A request addressed as worker.ts renderAddress() builds it.
   * @returns The rendered page, with the `Cache-Control` the cache keeps it by.
   */
  override fetch(request: Request): Promise<Response> {
    return render(request, this.env, { shell });
  }
}

export default {
  /**
   * Handles one request.
   *
   * @param request - The incoming request.
   * @param env - Bindings: the static assets.
   * @param ctx - The request context.
   * @returns The response.
   */
  fetch(request, env, ctx) {
    return handle(request, env, {
      shell,
      pages: (address) => ctx.exports.CachedPages.fetch(address),
    });
  },
} satisfies ExportedHandler<Env>;
