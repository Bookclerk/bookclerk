/**
 * Ids of shows and episodes: name-based UUIDs (version 5, RFC 9562), so the
 * same feed gives the same ids at every library and on every read.
 */

/** The namespace the podcast namespace specification sets for `podcast:guid`. */
const PODCAST_NAMESPACE = "ead4c236-bf58-58c6-a2c6-a6b28d128cb6";

/**
 * SHA-1 of some bytes. An isolate has only an asynchronous one, and a feed
 * needs thousands in a row.
 *
 * @param data - The bytes.
 * @returns The 20-byte digest.
 */
export function sha1(data: Uint8Array): Uint8Array {
  const length = (((data.length + 8) >> 6) + 1) << 6;
  const block = new Uint8Array(length);
  block.set(data);
  block[data.length] = 0x80;
  const view = new DataView(block.buffer);
  view.setUint32(length - 8, Math.floor(data.length / 0x2000_0000));
  view.setUint32(length - 4, data.length << 3);
  const h = new Uint32Array([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0]);
  const w = new Uint32Array(80);
  const rotate = (x: number, n: number): number => (x << n) | (x >>> (32 - n));
  for (let at = 0; at < length; at += 64) {
    for (let i = 0; i < 80; i += 1) {
      w[i] =
        i < 16
          ? view.getUint32(at + i * 4)
          : rotate(
              (w[i - 3] as number) ^
                (w[i - 8] as number) ^
                (w[i - 14] as number) ^
                (w[i - 16] as number),
              1,
            );
    }
    let [a, b, c, d, e] = h as unknown as [number, number, number, number, number];
    for (let i = 0; i < 80; i += 1) {
      const [f, k] =
        i < 20
          ? [(b & c) | (~b & d), 0x5a827999]
          : i < 40
            ? [b ^ c ^ d, 0x6ed9eba1]
            : i < 60
              ? [(b & c) | (b & d) | (c & d), 0x8f1bbcdc]
              : [b ^ c ^ d, 0xca62c1d6];
      const next = (rotate(a, 5) + f + e + k + (w[i] as number)) | 0;
      [a, b, c, d, e] = [next, a, rotate(b, 30), c, d];
    }
    for (const [i, value] of [a, b, c, d, e].entries()) h[i] = (h[i] as number) + value;
  }
  const out = new Uint8Array(20);
  const digest = new DataView(out.buffer);
  for (const [i, value] of h.entries()) digest.setUint32(i * 4, value);
  return out;
}

/**
 * A version 5 UUID.
 *
 * @param namespace - The UUID that names are within.
 * @param name - The name.
 * @returns The UUID, in lower case.
 */
export function uuid5(namespace: string, name: string): string {
  const space = namespace.replaceAll("-", "").match(/../g) ?? [];
  const text = new TextEncoder().encode(name);
  const data = new Uint8Array(space.length + text.length);
  data.set(space.map((pair) => Number.parseInt(pair, 16)));
  data.set(text, space.length);
  const digest = sha1(data).slice(0, 16);
  digest[6] = ((digest[6] as number) & 0x0f) | 0x50;
  digest[8] = ((digest[8] as number) & 0x3f) | 0x80;
  const hex = [...digest].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
}

/**
 * The id of the show at an address, computed as the podcast namespace says
 * a feed without a `podcast:guid` gets one: over the address without its
 * scheme and trailing slashes. The GUID a feed claims for itself is never
 * used, since any feed can claim any other's.
 *
 * @param address - The feed's address.
 * @returns The id.
 */
export function showId(address: string): string {
  return uuid5(PODCAST_NAMESPACE, address.replace(/^[a-z]+:\/\//i, "").replace(/\/+$/, ""));
}

/**
 * The id of an episode, which tells nothing of the feed's own id for it:
 * that may be a link that carries a member's key.
 *
 * @param show - The show's id.
 * @param guid - The feed's own id for the episode.
 * @returns The id.
 */
export function episodeId(show: string, guid: string): string {
  return uuid5(show, guid);
}
