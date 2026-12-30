/**
 * A stand-in for the catalog's contribution routes, which checks every
 * signature. The service's own test (`tools/catalog/plugin-contribution.test.ts`)
 * runs the same client against the real ones.
 */

import { createHash, createPublicKey, verify } from "node:crypto";

import { createTestKv, type TestKv } from "@bookclerk/plugin-sdk/testkit";

import type { StoredCopy, StoredPrint } from "../../src/contribute.ts";
import type { StoredListing } from "../../src/claims.ts";
import {
  Intake,
  INTAKE_PATHS,
  signerOf,
  type Claim,
  type Heard,
  type Offer,
} from "../../src/intake.ts";
import { ORIGIN } from "../../src/protocol.ts";
import { NOW_MS } from "./service.ts";

/** The seed 00 01 … 1f as the library keeps it. */
export const SEED = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

/** Its public key. */
export const KEY = "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg";

/** One request the stand-in took. */
export interface Taken {
  /** Its path. */
  readonly path: string;
  /** Its offers; empty for another route. */
  readonly offers: readonly Offer[];
  /** Its claims; empty for another route. */
  readonly claims: readonly Claim[];
  /** Its vectors; absent for another route. */
  readonly vectors?: readonly Heard[];
}

/**
 * SHA-256 of some bytes.
 *
 * @param bytes - The bytes.
 * @param as - The digest's spelling.
 * @returns The digest.
 */
export function sha256(bytes: Uint8Array | string, as: "hex" | "base64url"): string {
  return createHash("sha256").update(bytes).digest(as);
}

/**
 * Whether a text carries a key's signature.
 *
 * @param key - The public key, base64url.
 * @param text - The text.
 * @param signature - The signature, base64url.
 * @returns Whether it holds.
 */
function signed(key: string, text: string, signature: string): boolean {
  const publicKey = createPublicKey({
    key: { kty: "OKP", crv: "Ed25519", x: key },
    format: "jwk",
  });
  return verify(null, Buffer.from(text), publicKey, Buffer.from(signature, "base64url"));
}

/** The stand-in and what a test looks at. */
export interface Standin {
  /** A connection to it. */
  readonly intake: Intake;
  /** The requests it took, in order. */
  readonly taken: Taken[];
  /** Keys it knows. */
  readonly keys: Set<string>;
  /** Fingerprints it holds, by base64url digest. */
  readonly held: Map<string, Uint8Array>;
  /** The clock. */
  readonly now: () => number;
  /**
   * Moves the clock instead of taking time.
   *
   * @param ms - How long to wait.
   */
  readonly sleep: (ms: number) => Promise<void>;
  /**
   * Moves the clock.
   *
   * @param ms - How far.
   */
  pass(ms: number): void;
}

/**
 * Starts a stand-in that knows no key.
 *
 * @param change - Replaces an answer by returning one, given the path and
 *   how many requests came before it.
 * @returns The stand-in.
 */
export async function standin(
  change: (path: string, count: number) => Response | undefined = () => undefined,
): Promise<Standin> {
  let clock = NOW_MS;
  let count = 0;
  const taken: Taken[] = [];
  const keys = new Set<string>();
  const held = new Map<string, Uint8Array>();
  const answer = (error: string, status: number): Response => Response.json({ error }, { status });
  const sleep = async (ms: number): Promise<void> => {
    clock += ms;
  };
  const intake = new Intake({
    signer: await signerOf(SEED),
    now: () => clock,
    sleep,
    workBits: 4,
    fetch: async (url, init) => {
      const path = url.slice(ORIGIN.length);
      const changed = change(path, count++);
      if (changed !== undefined) return changed;
      const headers = new Headers(init.headers);
      const body = init.body as Uint8Array;
      if (path === INTAKE_PATHS.keys) {
        const { v, key, at, nonce, sig } = JSON.parse(new TextDecoder().decode(body)) as Record<
          string,
          string
        >;
        const text = `bookclerk-catalog-register:v1:${url}:${key}:${at}:${nonce}`;
        if (Number(v) !== 1 || !sha256(text, "hex").startsWith("0")) return answer("work", 403);
        if (!signed(key ?? "", text, sig ?? "")) return answer("signature", 403);
        taken.push({ path, offers: [], claims: [] });
        keys.add(key ?? "");
        return Response.json({ key: sha256(Buffer.from(key ?? "", "base64url"), "base64url") });
      }
      const key = headers.get("x-catalog-key") ?? "";
      const at = headers.get("x-catalog-at") ?? "";
      if (!keys.has(key)) return answer("unregistered", 403);
      if (Math.abs(Number(at) - clock / 1000) > 300) return answer("stale", 403);
      const digest = sha256(body, "base64url");
      const text = `bookclerk-catalog-signed:v1:${url}:${key}:${at}:${digest}`;
      if (!signed(key, text, headers.get("x-catalog-signature") ?? ""))
        return answer("signature", 403);
      if (path === INTAKE_PATHS.prints) {
        if (headers.get("content-type") !== "application/octet-stream") return answer("type", 415);
        taken.push({ path, offers: [], claims: [] });
        held.set(digest, body);
        return Response.json({ accepted: true });
      }
      if (path === INTAKE_PATHS.claims) {
        const { claims } = JSON.parse(new TextDecoder().decode(body)) as { claims: Claim[] };
        taken.push({ path, offers: [], claims });
        return Response.json({ answers: claims.map(() => "accepted") });
      }
      if (path === INTAKE_PATHS.heard) {
        const { vectors } = JSON.parse(new TextDecoder().decode(body)) as { vectors: Heard[] };
        taken.push({ path, offers: [], claims: [], vectors });
        return Response.json({ answers: vectors.map(() => "accepted") });
      }
      const { offers } = JSON.parse(new TextDecoder().decode(body)) as { offers: Offer[] };
      taken.push({ path, offers, claims: [] });
      return Response.json({
        answers: offers.map((offer) => (held.has(offer.digest) ? "counted" : "send")),
      });
    },
  });
  return {
    intake,
    taken,
    keys,
    held,
    now: () => clock,
    sleep,
    pass: (ms) => {
      clock += ms;
    },
  };
}

/** A library with fingerprints. */
export class Library {
  /** Its copies, in the order it lists them. */
  readonly copies: StoredCopy[] = [];
  /** Its fingerprints' bytes, by hex digest. */
  readonly bytes = new Map<string, Uint8Array>();
  /** The cursors it was asked with; the first page's is empty. */
  readonly asked: string[] = [];
  /** Copies on a page. */
  readonly page: number;
  /** The plugin's notes. */
  readonly notes: TestKv;

  /**
   * Creates an empty library.
   *
   * @param now - The clock its notes expire by.
   * @param page - Copies on a page.
   */
  constructor(now: () => number, page = 100) {
    this.notes = createTestKv({ now });
    this.page = page;
  }

  /**
   * Stores a fingerprint.
   *
   * @param seed - Which one.
   * @param hashes - How many hashes it has.
   * @returns How the library lists it.
   */
  print(seed: number, hashes = 3): StoredPrint {
    const bytes = new Uint8Array(1 + 4 * hashes);
    const view = new DataView(bytes.buffer);
    bytes[0] = 1;
    for (let i = 0; i < hashes; i++) view.setUint32(1 + 4 * i, seed * 1000 + i);
    const digest = sha256(bytes, "hex");
    this.bytes.set(digest, bytes);
    return {
      algorithm: "chromaprint-1",
      digest,
      hashes,
      durationMs: Math.round(hashes * 123.81),
    };
  }

  /**
   * Stores a copy bought from a store.
   *
   * @param isbn - The edition's ISBN.
   * @param files - Its files.
   */
  buy(isbn: string, ...files: StoredPrint[]): void {
    this.copies.push({
      storeIdentifiers: [{ scheme: "isbn", value: isbn }],
      store: "libro",
      files,
    });
  }

  /**
   * Lists the copies.
   *
   * @param query - Where to continue.
   * @returns One page.
   */
  async list(query: {
    cursor?: string;
  }): Promise<{ readonly copies: readonly StoredCopy[]; readonly cursor?: string }> {
    this.asked.push(query.cursor ?? "");
    const at = Number(query.cursor ?? 0);
    const next = at + this.page;
    return {
      copies: this.copies.slice(at, next),
      ...(next < this.copies.length ? { cursor: String(next) } : {}),
    };
  }

  /**
   * Reads at most five bytes of a fingerprint.
   *
   * @param read - Its digest and the first byte wanted.
   * @returns The bytes and the size of the whole.
   */
  async get(read: {
    digest: string;
    offset: number;
  }): Promise<{ readonly bytes: Uint8Array; readonly size: number }> {
    const bytes = this.bytes.get(read.digest);
    if (bytes === undefined) throw Object.assign(new Error("gone"), { code: "not_found" });
    return { bytes: bytes.slice(read.offset, read.offset + 5), size: bytes.length };
  }
}

/**
 * Reads the languages these tests use, as the SDK's `normalizeLanguage` does.
 *
 * @param raw - The store's text.
 * @returns The code.
 */
export function languageOf(raw: string): string | undefined {
  return new Map([
    ["English", "en"],
    ["Quenya", "quenya"],
  ]).get(raw);
}

/** What an Audible listing says, with every fact. */
export const HOBBIT: StoredListing = {
  identifiers: [
    { scheme: "isbn", value: "9780593135204" },
    { scheme: "asin", value: "B0036I54I6" },
  ],
  sourcePackage: "bookclerk/bookclerk-plugin-source-audible",
  mediaKind: "audio",
  title: "The Hobbit",
  subtitle: "Or There and Back Again",
  authors: ["J. R. R. Tolkien"],
  narrators: ["Rob Inglis"],
  series: [{ name: "Middle-earth", position: "1" }],
  publisher: "Recorded Books",
  publishedAt: "2012-10-08T00:00:00Z",
  lengthMinutes: 666,
  language: "English",
  abridgement: "unabridged",
};

/**
 * A valid ISBN-13.
 *
 * @param n - Which one.
 * @returns The ISBN.
 */
export function isbn(n: number): string {
  const body = `978${String(n).padStart(9, "0")}`;
  const sum = [...body].reduce((total, d, i) => total + Number(d) * (i % 2 === 0 ? 1 : 3), 0);
  return `${body}${(10 - (sum % 10)) % 10}`;
}
