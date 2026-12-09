// Bookclerk global catalog Worker (docs/adr/global-catalog.md).
//
// Served under api.bookclerk.app/catalog/ once deployed. This first version
// answers health checks only; lookups read the static Parquet files in R2
// through the CDN and never reach the Worker.

/** Path prefix the Worker serves under on the shared API host. */
export const BASE_PATH = "/catalog";

/** Headers on every response. */
const SECURITY_HEADERS: Readonly<Record<string, string>> = {
  "content-security-policy": "default-src 'none'; frame-ancestors 'none'",
  "x-content-type-options": "nosniff",
  "referrer-policy": "no-referrer",
  "cache-control": "no-store",
};

/**
 * A plain-text response with the security headers.
 *
 * @param body - Response text.
 * @param status - HTTP status.
 * @param extra - More headers.
 * @returns The response.
 */
function reply(body: string, status: number, extra: Record<string, string> = {}): Response {
  return new Response(body, {
    status,
    headers: { "content-type": "text/plain; charset=utf-8", ...SECURITY_HEADERS, ...extra },
  });
}

/**
 * Handles one request.
 *
 * @param request - The request.
 * @returns The response.
 */
export function handle(request: Request): Response {
  const url = new URL(request.url);
  if (request.method !== "GET" && request.method !== "HEAD")
    return reply("method not allowed\n", 405, { allow: "GET, HEAD" });
  switch (url.pathname) {
    case `${BASE_PATH}/health`:
      return reply("ok\n", 200);
    case "/robots.txt":
      return reply("User-agent: *\nDisallow: /\n", 200);
    default:
      return reply("not found\n", 404);
  }
}

export default {
  fetch(request: Request): Response {
    return handle(request);
  },
} satisfies ExportedHandler;
