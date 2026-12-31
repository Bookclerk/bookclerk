/** Ephemeral Actions-only entry point. No contribution, import or administrative routes. */
import worker, { SESSION_PATH, LOOKUP_PATH, RECORDS_PATH, type Env } from "./worker.ts";

/** Separate from both production sign-in and the B2 keys. */
interface Stage extends Env {
  /** Single-run bearer credential. */
  STAGE_KEY: string;
  /** Stop accepting traffic even if the runner dies before cleanup. */
  STAGE_UNTIL: string;
}

export default {
  /** Delegate only authenticated benchmark traffic to the normal catalog handler. */
  async fetch(request: Request, env: Stage, ctx: ExecutionContext): Promise<Response> {
    const value = request.headers.get("x-stage-key");
    const encode = new TextEncoder();
    if (
      !(Date.now() < Number(env.STAGE_UNTIL)) ||
      !value ||
      !env.STAGE_KEY ||
      !/^[a-f0-9]{64}$/.test(value) ||
      !crypto.subtle.timingSafeEqual(encode.encode(value), encode.encode(env.STAGE_KEY)) ||
      request.method !== "POST" ||
      ![SESSION_PATH, LOOKUP_PATH, RECORDS_PATH].includes(new URL(request.url).pathname)
    )
      return new Response(null, { status: 404 });
    // Wrangler proxies through a transient host. Both ends sign a fixed staging origin.
    const url = new URL(request.url);
    return worker.fetch(new Request("https://stage.invalid" + url.pathname, request), env, ctx);
  },
};
