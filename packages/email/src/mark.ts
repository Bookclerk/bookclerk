/**
 * The Bookclerk mark the branded layout shows in its header: a 64-pixel PNG
 * drawn at 30, so it stays sharp on dense screens. It travels inside each
 * message as an inline image (`cid:`), so nothing is fetched to show it.
 *
 * The bytes are `assets/mark-64.png`; a test checks they match.
 *
 * @module
 */

import { MARK_CONTENT_ID } from "./ids.ts";

/** The PNG, base64. */
const MARK_PNG_BASE64 =
  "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";

/**
 * The mark's PNG bytes.
 *
 * @returns A fresh copy of the bytes.
 */
export function markPng(): Uint8Array {
  return Uint8Array.from(atob(MARK_PNG_BASE64), (c) => c.charCodeAt(0));
}

/** The mark as an inline image for `buildMessage`. */
export const MARK_IMAGE = {
  contentId: MARK_CONTENT_ID,
  contentType: "image/png",
  filename: "bookclerk.png",
} as const;
