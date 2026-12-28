/**
 * Contributing to the catalog service: the lasting key, its registration,
 * the two fingerprint routes and the routes for what stores say about
 * editions and what was heard in recordings
 * (docs/adr/global-catalog.md#fingerprint-intake, #edition-claims and
 * #content-vectors).
 *
 * The contributor key only ever signs contributions. Reads sign in with
 * keys of their own (`client.ts`), so nothing the service sees ties a
 * lookup to a library that contributes. Like `protocol.ts`, this module
 * names no SDK type, so the service's own tests can import it.
 */

import { proof, readCapped, type Fetch } from "./client.ts";
import { ORIGIN, base64Url } from "./protocol.ts";

/** Paths of the routes a contributor calls. */
export const INTAKE_PATHS = {
  keys: "/catalog/v1/keys",
  offer: "/catalog/v1/fingerprints/offer",
  prints: "/catalog/v1/fingerprints",
  claims: "/catalog/v1/claims",
  heard: "/catalog/v1/content-vectors",
} as const;

/** Leading zero bits a registration's hash needs: about 17 million tries. */
export const REGISTRATION_WORK_BITS = 24;

/** Most offers in one request. */
export const MAX_OFFERS = 50;

/** Most identifiers on one offer. */
export const MAX_OFFER_IDS = 8;

/** Most claims in one request. */
export const MAX_CLAIMS = 100;

/**
 * Most vectors in one request. The library's page holds as many, and never
 * names more files than fit in one.
 */
export const MAX_HEARD = 32;

/** Largest fingerprint the service takes, in bytes. */
export const MAX_PRINT_BYTES = 1 + 4 * 3_000_000;

/**
 * Nonces tried before the search yields: about a second, so a lookup that
 * arrives meanwhile is still answered in time.
 */
export const SLICE_TRIES = 250_000;

/** Milliseconds between two requests, which stays under the service's 300 a minute. */
export const REQUEST_SPACING_MS = 250;

/** Longest a request may take before it is abandoned, in milliseconds. */
const TIMEOUT_MS = 120_000;

/** Largest answer read, in bytes: a full one is 100 words. */
const MAX_ANSWER_BYTES = 64 * 1024;

/** Bytes of an Ed25519 seed. */
const SEED_BYTES = 32;

/** DER of a PKCS #8 Ed25519 private key up to its seed (RFC 8410). */
const PKCS8_PREFIX = [
  0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/** One audio file's fingerprint, offered under its edition's identifiers. */
export interface Offer {
  /** The edition's identifiers, `[scheme, value]`, 1 to {@link MAX_OFFER_IDS}. */
  readonly ids: readonly (readonly [string, string])[];
  /** Which of the copy's audio files this is, from 0. */
  readonly part: number;
  /** How many audio files the copy has. */
  readonly parts: number;
  /** How the fingerprint was made. */
  readonly algorithm: string;
  /** SHA-256 of its bytes, 43 base64url characters. */
  readonly digest: string;
  /** Hashes in it. */
  readonly hashes: number;
  /** Length of the audio in milliseconds. */
  readonly duration_ms: number;
}

/** What one store says about an edition; a fact it does not give is absent. */
export interface ClaimData {
  /** Title. */
  readonly title: string;
  /** Subtitle. */
  readonly subtitle?: string;
  /** Authors' names, in the store's order. */
  readonly authors?: readonly string[];
  /** Narrators' names, in the store's order. */
  readonly narrators?: readonly string[];
  /** Publisher or imprint. */
  readonly publisher?: string;
  /** Publication date: a year, a month or a day. */
  readonly published?: string;
  /** Runtime in whole minutes. */
  readonly minutes?: number;
  /** Language code, lowercase. */
  readonly language?: string;
  /** Whether the text is shortened. */
  readonly abridged?: boolean;
  /** Its carrier. */
  readonly media?: "audio" | "ebook" | "print";
  /** Series it is listed in. */
  readonly series?: readonly { readonly name: string; readonly position?: string }[];
}

/** One store's word about one edition. */
export interface Claim {
  /** What it is about. */
  readonly kind: "edition";
  /** The public name of the package that read the store. */
  readonly source: string;
  /** The edition's identifiers, `[scheme, value]`. */
  readonly ids: readonly (readonly [string, string])[];
  /** What the store says. */
  readonly data: ClaimData;
}

/** What was heard in one recording. */
export interface Heard {
  /** Digests of its audio files' fingerprints in playing order, base64url. */
  readonly files: readonly string[];
  /** The embedding model's id. */
  readonly model: string;
  /** How the transcript was cut into the texts embedded. */
  readonly format: number;
  /** Whether only parts of the book were listened to. */
  readonly sampled: boolean;
  /** How much was listened to, in milliseconds. */
  readonly covered_ms: number;
  /** The vector, one signed byte a number, base64. */
  readonly vector: string;
}

/** What the service answers to one claim or vector. */
const CLAIM_ANSWERS = ["accepted", "known", "later", "refused"] as const;

/** One of {@link CLAIM_ANSWERS}. */
export type ClaimAnswer = (typeof CLAIM_ANSWERS)[number];

/** What the service answers to one offer. */
const ANSWERS = ["send", "counted", "full", "later", "refused"] as const;

/** One of {@link ANSWERS}. */
export type OfferAnswer = (typeof ANSWERS)[number];

/**
 * Why a contribution was not taken:
 *
 * - `unregistered`: the service does not know the key.
 * - `not_asked`: it has no open ask for the uploaded fingerprint.
 * - `slow`: it asked for fewer requests.
 * - `clock`: it reads another time than this machine.
 * - `closed`: it takes no contributions now, or cannot be reached.
 * - `rejected`: it does not understand the request, or its answer is not
 *   understood here.
 */
export type IntakeReason = "unregistered" | "not_asked" | "slow" | "clock" | "closed" | "rejected";

/** A contribution the service did not take. */
export class IntakeFailure extends Error {
  /** Why. */
  readonly reason: IntakeReason;

  /**
   * Creates a failure.
   *
   * @param reason - Why the contribution was not taken.
   * @param message - What happened, for the log.
   */
  constructor(reason: IntakeReason, message: string) {
    super(message);
    this.name = "IntakeFailure";
    this.reason = reason;
  }
}

/**
 * The text a registration hashes and signs.
 *
 * @param url - The registration route's address.
 * @param key - The public key, base64url.
 * @param at - Current time, whole seconds since the Unix epoch.
 * @param nonce - The nonce tried.
 * @returns The text.
 */
export function registrationText(url: string, key: string, at: number, nonce: number): string {
  return `bookclerk-catalog-register:v1:${url}:${key}:${at}:${nonce}`;
}

/**
 * The text a contribution signs.
 *
 * @param url - The route's address.
 * @param key - The public key, base64url.
 * @param at - Current time, whole seconds since the Unix epoch.
 * @param bodyDigest - SHA-256 of the body.
 * @returns The text.
 */
export function signedText(url: string, key: string, at: number, bodyDigest: Uint8Array): string {
  return `bookclerk-catalog-signed:v1:${url}:${key}:${at}:${base64Url(bodyDigest)}`;
}

/**
 * Reads the answers to a batch.
 *
 * @param body - Parsed JSON body.
 * @param count - How many items were sent.
 * @param words - The answers this version knows.
 * @returns One answer per item, in order. Any other word counts as
 *   `refused`, which asks nothing more of the plugin.
 * @throws {IntakeFailure} `rejected` when the body is not that many answers.
 */
function parseAnswers<Word extends string>(
  body: unknown,
  count: number,
  words: readonly Word[],
): (Word | "refused")[] {
  const answers =
    typeof body === "object" && body !== null && Object.hasOwn(body, "answers")
      ? (body as { answers: unknown }).answers
      : undefined;
  if (!Array.isArray(answers) || answers.length !== count)
    throw new IntakeFailure("rejected", "The catalog's answers are malformed");
  return (answers as unknown[]).map(
    (answer) => words.find((known) => known === answer) ?? "refused",
  );
}

/**
 * Reads the answer to some offers.
 *
 * @param body - Parsed JSON body.
 * @param count - How many offers were sent.
 * @returns One answer per offer, in order; `refused` for an unknown word.
 * @throws {IntakeFailure} `rejected` when the body is not that many answers.
 */
export function parseOfferAnswers(body: unknown, count: number): OfferAnswer[] {
  return parseAnswers(body, count, ANSWERS);
}

/**
 * Reads the answer to some claims.
 *
 * @param body - Parsed JSON body.
 * @param count - How many claims were sent.
 * @returns One answer per claim, in order; `refused` for an unknown word.
 * @throws {IntakeFailure} `rejected` when the body is not that many answers.
 */
export function parseClaimAnswers(body: unknown, count: number): ClaimAnswer[] {
  return parseAnswers(body, count, CLAIM_ANSWERS);
}

/**
 * Why an error status was answered.
 *
 * @param status - The HTTP status, not 200.
 * @param body - The start of the body.
 * @returns The reason.
 */
function reasonOf(status: number, body: Uint8Array | undefined): IntakeReason {
  if (status === 429) return "slow";
  if (status === 409) return "not_asked";
  if (status === 403) {
    const text = new TextDecoder().decode(body);
    if (text.includes('"unregistered"')) return "unregistered";
    if (text.includes('"stale"')) return "clock";
    return "rejected";
  }
  return status === 404 || status >= 500 ? "closed" : "rejected";
}

/** A contributor's key, ready to sign. */
export interface Signer {
  /** The public key, 43 base64url characters. */
  readonly key: string;
  /**
   * Signs some bytes.
   *
   * @param bytes - What to sign.
   * @returns The signature, 86 base64url characters.
   */
  sign(bytes: Uint8Array<ArrayBuffer>): Promise<string>;
}

/**
 * Makes a signer of the secret the library keeps.
 *
 * @param secret - The Ed25519 seed, 43 base64url characters.
 * @returns The signer.
 * @throws {TypeError} When the secret is not 32 bytes of base64url. The
 *   message does not repeat it.
 */
export async function signerOf(secret: string): Promise<Signer> {
  if (!/^[A-Za-z0-9_-]{43}$/.test(secret))
    throw new TypeError("the contributor key is not 32 bytes of base64url");
  const seed = atob(secret.replaceAll("-", "+").replaceAll("_", "/"));
  const der = new Uint8Array(PKCS8_PREFIX.length + SEED_BYTES);
  der.set(PKCS8_PREFIX);
  for (let i = 0; i < SEED_BYTES; i++) der[PKCS8_PREFIX.length + i] = seed.charCodeAt(i);
  const algorithm = { name: "Ed25519" };
  // Extractable only for as long as it takes to learn the public half.
  const open = await crypto.subtle.importKey("pkcs8", der, algorithm, true, ["sign"]);
  const { x } = (await crypto.subtle.exportKey("jwk", open)) as JsonWebKey;
  if (x === undefined) throw new TypeError("the contributor key has no public half");
  const key = await crypto.subtle.importKey("pkcs8", der, algorithm, false, ["sign"]);
  return {
    key: x,
    sign: async (bytes) =>
      base64Url(new Uint8Array(await crypto.subtle.sign(algorithm, key, bytes))),
  };
}

/** How a contributor reaches the service. */
export interface IntakeOptions {
  /** `fetch` to call. */
  readonly fetch: Fetch;
  /** The library's contributor key. */
  readonly signer: Signer;
  /** Current time, milliseconds since the Unix epoch. */
  readonly now: () => number;
  /** Waits some milliseconds. */
  readonly sleep: (ms: number) => Promise<void>;
  /** Zero bits a registration must find; the service's when left out. */
  readonly workBits?: number;
}

/** A contributor's connection to the service. */
export class Intake {
  /** How to reach the service. */
  private readonly options: IntakeOptions;

  /**
   * Creates a connection; it sends nothing by itself.
   *
   * @param options - How to reach the service.
   */
  constructor(options: IntakeOptions) {
    this.options = options;
  }

  /**
   * Current time.
   *
   * @returns Whole seconds since the Unix epoch.
   */
  private seconds(): number {
    return Math.floor(this.options.now() / 1000);
  }

  /**
   * Sends one POST and reads its answer.
   *
   * @param path - The route.
   * @param type - Content type of the body.
   * @param body - The body.
   * @param headers - Further headers.
   * @returns The answer's JSON.
   * @throws {IntakeFailure} When the request fails or is not answered 200.
   */
  private async post(
    path: string,
    type: string,
    body: Uint8Array<ArrayBuffer>,
    headers: Readonly<Record<string, string>> = {},
  ): Promise<unknown> {
    await this.options.sleep(REQUEST_SPACING_MS);
    let status: number;
    let answer: Uint8Array | undefined;
    try {
      const response = await this.options.fetch(`${ORIGIN}${path}`, {
        method: "POST",
        headers: { accept: "application/json", "content-type": type, ...headers },
        body,
        redirect: "manual",
        signal: AbortSignal.timeout(TIMEOUT_MS),
      });
      status = response.status;
      answer = await readCapped(response, MAX_ANSWER_BYTES);
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      throw new IntakeFailure("closed", `The catalog could not be reached: ${reason}`);
    }
    if (status !== 200)
      throw new IntakeFailure(reasonOf(status, answer), `The catalog answered HTTP ${status}`);
    try {
      return JSON.parse(new TextDecoder().decode(answer)) as unknown;
    } catch {
      throw new IntakeFailure("rejected", "The catalog sent an answer that is not JSON");
    }
  }

  /**
   * Sends one signed contribution.
   *
   * @param path - The route.
   * @param type - Content type of the body.
   * @param body - The body.
   * @returns The answer's JSON.
   * @throws {IntakeFailure} When it is not taken.
   */
  private async contribute(
    path: string,
    type: string,
    body: Uint8Array<ArrayBuffer>,
  ): Promise<unknown> {
    const { signer } = this.options;
    const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", body));
    const at = this.seconds();
    const text = signedText(`${ORIGIN}${path}`, signer.key, at, digest);
    return this.post(path, type, body, {
      "x-catalog-key": signer.key,
      "x-catalog-at": String(at),
      "x-catalog-signature": await signer.sign(new TextEncoder().encode(text)),
    });
  }

  /**
   * Registers the key, which takes about a minute of hashing. The work is
   * done in slices, each signed at its own time, since the service takes no
   * registration older than five minutes; no slice builds on another, so
   * one given up here costs nothing when the next run starts over.
   *
   * @param more - Asked before each slice whether to go on.
   * @returns Whether the key is registered; false when `more` said no first.
   * @throws {IntakeFailure} When the service does not register it.
   */
  async register(more: () => boolean): Promise<boolean> {
    const { signer, sleep, workBits = REGISTRATION_WORK_BITS } = this.options;
    const url = `${ORIGIN}${INTAKE_PATHS.keys}`;
    // Nonces go on across slices: two slices can start in the same second.
    for (let first = 0; more(); first += SLICE_TRIES) {
      const at = this.seconds();
      const found = await proof(
        (nonce) => registrationText(url, signer.key, at, nonce),
        workBits,
        SLICE_TRIES,
        first,
      );
      if (found === undefined) {
        await sleep(0);
        continue;
      }
      const { nonce, text } = found;
      const body = JSON.stringify({
        v: 1,
        key: signer.key,
        at,
        nonce,
        sig: await signer.sign(text),
      });
      await this.post(INTAKE_PATHS.keys, "application/json", new TextEncoder().encode(body));
      return true;
    }
    return false;
  }

  /**
   * Offers some fingerprints.
   *
   * @param offers - 1 to {@link MAX_OFFERS} offers.
   * @returns One answer per offer, in order.
   * @throws {IntakeFailure} When the request is not taken.
   */
  async offer(offers: readonly Offer[]): Promise<OfferAnswer[]> {
    const body = new TextEncoder().encode(JSON.stringify({ v: 1, offers }));
    const answer = await this.contribute(INTAKE_PATHS.offer, "application/json", body);
    return parseOfferAnswers(answer, offers.length);
  }

  /**
   * States what stores say about some editions.
   *
   * @param claims - 1 to {@link MAX_CLAIMS} claims.
   * @returns One answer per claim, in order.
   * @throws {IntakeFailure} When the request is not taken.
   */
  async claim(claims: readonly Claim[]): Promise<ClaimAnswer[]> {
    const body = new TextEncoder().encode(JSON.stringify({ v: 1, claims }));
    const answer = await this.contribute(INTAKE_PATHS.claims, "application/json", body);
    return parseClaimAnswers(answer, claims.length);
  }

  /**
   * Sends what was heard in some recordings.
   *
   * @param vectors - 1 to {@link MAX_HEARD} recordings' vectors.
   * @returns One answer per vector, in order.
   * @throws {IntakeFailure} When the request is not taken.
   */
  async hear(vectors: readonly Heard[]): Promise<ClaimAnswer[]> {
    const body = new TextEncoder().encode(JSON.stringify({ v: 1, vectors }));
    const answer = await this.contribute(INTAKE_PATHS.heard, "application/json", body);
    return parseClaimAnswers(answer, vectors.length);
  }

  /**
   * Uploads a fingerprint the service asked for.
   *
   * @param print - Its bytes.
   * @throws {IntakeFailure} When it is not taken.
   */
  async upload(print: Uint8Array<ArrayBuffer>): Promise<void> {
    await this.contribute(INTAKE_PATHS.prints, "application/octet-stream", print);
  }
}
