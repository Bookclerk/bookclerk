/**
 * Short-lived library selections for private Discord controls. The Worker's
 * opaque value is bound to this library, the Discord user and their current
 * patron link. It conveys no permission to read a book.
 */
import { base64url } from "./connection.ts";
import type { Store } from "./store.ts";

/** Fifteen minutes from selection to expiry, in seconds. */
const LIFETIME = 15 * 60;

/** ASCII work IDs, shelf fingerprints and edition references that fit a private control. */
const LOCAL_ID = /^[A-Za-z0-9_-]{1,36}$/;

/** A derived key for one library and linked reader. */
export interface Selections {
  /** Seals one local id for this reader. */
  seal(id: string): Promise<string | undefined>;
  /** Refuses expired, modified or another reader's selections. */
  open(value: string): Promise<string | undefined>;
}

/**
 * Creates selections without persisting searches or their results.
 *
 * @param store - The plugin's registration store.
 * @param now - Time of the request in Unix milliseconds.
 * @param user - Discord user who requested the search.
 * @param patron - Currently linked patron.
 * @param purpose - Separate work IDs, shelf fingerprints and wishlist editions.
 * @returns The reader's sealer, absent without a registration.
 */
export async function selections(
  store: Store,
  now: number,
  user: string,
  patron: string,
  purpose: "book" | "shelf" | "wish" = "book",
): Promise<Selections | undefined> {
  const signIn = await store.signIn();
  if (!signIn) return undefined;
  const encoder = new TextEncoder();
  const secret = await crypto.subtle.importKey(
    "raw",
    encoder.encode(signIn.secret),
    "HKDF",
    false,
    ["deriveKey"],
  );
  const key = await crypto.subtle.deriveKey(
    {
      name: "HKDF",
      hash: "SHA-256",
      salt: encoder.encode(signIn.library),
      info: encoder.encode(JSON.stringify(["bookclerk-discord-" + purpose + "-v1", user, patron])),
    },
    secret,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  const seconds = Math.floor(now / 1000);
  return {
    async seal(id) {
      // UUIDs fit, leaving room for the component prefix in the 100-character id.
      if (!LOCAL_ID.test(id)) return undefined;
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const plain = new Uint8Array(4 + id.length);
      new DataView(plain.buffer).setUint32(0, seconds + LIFETIME);
      plain.set(encoder.encode(id), 4);
      const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, plain);
      return base64url(new Uint8Array([...iv, ...new Uint8Array(sealed)]));
    },
    async open(value) {
      // 12-byte IV, 4-byte expiry, 1–36 ID bytes and a 16-byte tag.
      if (value.length < 44 || value.length > 91) return undefined;
      try {
        const bytes = Uint8Array.from(atob(value.replaceAll("-", "+").replaceAll("_", "/")), (c) =>
          c.charCodeAt(0),
        );
        if (base64url(bytes) !== value) return undefined;
        const plain = await crypto.subtle.decrypt(
          { name: "AES-GCM", iv: bytes.slice(0, 12) },
          key,
          bytes.slice(12),
        );
        const until = new DataView(plain).getUint32(0);
        if (until <= seconds || until > seconds + LIFETIME) return undefined;
        // Check every byte as ASCII so decoding cannot discard a leading BOM.
        const id = String.fromCharCode(...new Uint8Array(plain, 4));
        return LOCAL_ID.test(id) ? id : undefined;
      } catch {
        return undefined;
      }
    },
  };
}
