/**
 * Access tokens for Azure Monitor: an app registration's client secret
 * exchanged with Microsoft Entra ID, or the managed identity of the Azure
 * machine from its instance metadata service.
 *
 * Both answer with the OAuth token reply `@bookclerk/cloud-telemetry/oauth`
 * reads; the client secret travels only in the request body, never in a
 * URL or a log.
 *
 * @module
 */

import { requestToken, type AccessToken } from "@bookclerk/cloud-telemetry/oauth";
import type { Fetcher } from "@bookclerk/cloud-telemetry/send";

import { RESOURCE, type SignIn } from "./azure.ts";

/** Microsoft Entra ID's sign-in host for the public cloud. */
export const AUTHORITY = "https://login.microsoftonline.com";

/** The instance metadata service's token endpoint. */
export const IMDS_TOKEN_URL = "http://169.254.169.254/metadata/identity/oauth2/token";

/**
 * Gets a token the sign-in allows.
 *
 * @param signIn - How to sign in.
 * @param fetcher - Sends the request.
 * @param now - The clock.
 * @returns The token.
 * @throws {TokenError} When the request fails or is refused.
 */
export function fetchToken(
  signIn: SignIn,
  fetcher: Fetcher,
  now: () => number = Date.now,
): Promise<AccessToken> {
  if (signIn.kind === "clientSecret") {
    const form = new URLSearchParams({
      grant_type: "client_credentials",
      client_id: signIn.clientId,
      client_secret: signIn.clientSecret,
      scope: `${RESOURCE}/.default`,
    });
    return requestToken(
      fetcher,
      `${AUTHORITY}/${encodeURIComponent(signIn.tenantId)}/oauth2/v2.0/token`,
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: form.toString(),
      },
      "Entra ID token",
      now,
    );
  }
  const query = new URLSearchParams({ "api-version": "2018-02-01", resource: RESOURCE });
  if (signIn.clientId !== undefined) query.set("client_id", signIn.clientId);
  return requestToken(
    fetcher,
    `${IMDS_TOKEN_URL}?${query.toString()}`,
    { method: "GET", headers: { metadata: "true" } },
    "managed identity token",
    now,
  );
}
