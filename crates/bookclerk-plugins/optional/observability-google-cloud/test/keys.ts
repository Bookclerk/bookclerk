/** A throwaway RSA service account key for the tests. */

import { generateKeyPairSync, type KeyObject } from "node:crypto";

const pair = generateKeyPairSync("rsa", { modulusLength: 2048 });

/** The key's public half, to check signatures. */
export const PUBLIC_KEY: KeyObject = pair.publicKey;

/** The key's fields, as Google's JSON key file holds them. */
export const KEY_FIELDS = {
  type: "service_account",
  project_id: "my-project",
  private_key_id: "abc123",
  private_key: pair.privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
  client_email: "bookclerk@my-project.iam.gserviceaccount.com",
  client_id: "1",
  token_uri: "https://oauth2.googleapis.com/token",
};

/** The key file's text. */
export const KEY_JSON = JSON.stringify(KEY_FIELDS);
