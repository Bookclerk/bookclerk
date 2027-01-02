/** The first bytes of a feed value's SHA-256, represented as lowercase hexadecimal. */
export async function hashOf(text: string, bytes: number): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(digest, 0, bytes)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** The stable public episode id shared by feed ingestion, display and Apple track matching. */
export function episodeId(guid: string): Promise<string> {
  return hashOf(guid, 8);
}
