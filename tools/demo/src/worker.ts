// Entry point of the bookclerk-demo Worker (wrangler.toml `main`): the
// request handler and sweep from app.ts, and the container class from
// session.ts, which Cloudflare binds as SESSIONS.

import { DEFAULT_DEPS, handle, sweep } from "./app.ts";
import type { Env } from "./env.ts";

export { DemoSession } from "./session.ts";

export default {
  /**
   * Handles one request.
   *
   * @param request - The request.
   * @param env - Worker env.
   * @param ctx - Lets the daily count and the new-session alert finish after the response.
   * @returns The response.
   */
  fetch(request: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    return handle(request, env, { ...DEFAULT_DEPS, waitUntil: (work) => ctx.waitUntil(work) });
  },

  /**
   * The five-minute cron: ends overdue sessions and prunes old rows.
   *
   * @param _controller - Cron details (unused).
   * @param env - Worker env.
   * @param ctx - Lets the sweep finish after the handler returns.
   */
  scheduled(_controller: ScheduledController, env: Env, ctx: ExecutionContext): void {
    ctx.waitUntil(sweep(env));
  },
} satisfies ExportedHandler<Env>;
