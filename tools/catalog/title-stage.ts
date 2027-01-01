/** Ephemeral Actions-only entry point. No contribution, import or administrative routes. */
import {
  catalogRequest,
  SESSION_PATH,
  LOOKUP_PATH,
  RECORDS_PATH,
  SEARCH_PATH,
  FIELD_PATH,
  NAMES_PATH,
  PODCAST_SEARCH_PATH,
  EPISODE_SEARCH_PATH,
  type Env,
} from "./worker.ts";

/** Separate from both production sign-in and the B2 keys. */
interface Stage extends Env {
  /** Single-run bearer credential. */
  STAGE_KEY: string;
  /** Stop accepting traffic even if the runner dies before cleanup. */
  STAGE_UNTIL: string;
}

/** Authorize the temporary preview before handing off to catalog authentication. */
export function stageAllowed(
  method: string,
  path: string,
  value: string | null,
  key: string,
  until: string,
  now: number,
): boolean {
  if (
    method !== "POST" ||
    ![
      SESSION_PATH,
      LOOKUP_PATH,
      RECORDS_PATH,
      SEARCH_PATH,
      FIELD_PATH,
      NAMES_PATH,
      PODCAST_SEARCH_PATH,
      EPISODE_SEARCH_PATH,
    ].includes(path) ||
    !/^[1-9][0-9]{12}$/.test(until) ||
    !(now < Number(until)) ||
    !value ||
    !/^[a-f0-9]{64}$/.test(value) ||
    !/^[a-f0-9]{64}$/.test(key)
  )
    return false;
  const encoder = new TextEncoder();
  return crypto.subtle.timingSafeEqual(encoder.encode(value), encoder.encode(key));
}

export default {
  /** Delegate only authenticated benchmark traffic to the normal catalog handler. */
  async fetch(request: Request, env: Stage, ctx: ExecutionContext): Promise<Response> {
    const url = new URL(request.url);
    if (
      !stageAllowed(
        request.method,
        url.pathname,
        request.headers.get("x-stage-key"),
        env.STAGE_KEY,
        env.STAGE_UNTIL,
        Date.now(),
      )
    )
      return new Response(null, { status: 404 });
    // Wrangler proxies through a transient host. Both ends sign a fixed staging origin.
    // One empty namespace per benchmark. Never evict or prime the live range cache.
    const cache = await caches.open("catalog-stage-" + env.STAGE_UNTIL);
    return catalogRequest(
      new Request("https://stage.invalid" + url.pathname, request),
      env,
      ctx,
      cache,
    );
  },
};
