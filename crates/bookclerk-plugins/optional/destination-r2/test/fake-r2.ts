/**
 * An in-memory R2: the bucket's S3 API (path style, SigV4 checked by an
 * independent implementation over Node's crypto), the Queues HTTP pull API
 * and the account calls the guided setup makes. Its `fetch` stands in for
 * the isolate's.
 */

import { createHash, createHmac } from "node:crypto";

/** The fake account. */
export const ACCOUNT = "3f4b7e3dcab231cbfdaa90a6a28bd548";
/** The fake bucket. */
export const BUCKET = "books";
/** The S3 endpoint origin. */
export const ENDPOINT = `https://${ACCOUNT}.r2.cloudflarestorage.com`;
/** The access key the fake accepts. */
export const KEY_ID = "a".repeat(32);
/** Its secret. */
export const SECRET = "s".repeat(64);
/** The queue's id. */
export const QUEUE = "b".repeat(32);
/** The queue API token the fake accepts. */
export const QUEUE_TOKEN = "queue-token";

/** One stored object. */
export interface FakeObject {
  /** Body. */
  data: Uint8Array;
  /** Quoted ETag. */
  etag: string;
  /** Content type. */
  contentType: string | null;
  /** `x-amz-meta-*` values, by name without the prefix. */
  meta: Record<string, string>;
  /** Modification time, Unix ms. */
  modified: number;
}

/** An upload in progress. */
interface FakeUpload {
  /** Full key. */
  key: string;
  /** Content type. */
  contentType: string | null;
  /** Metadata. */
  meta: Record<string, string>;
  /** Parts by number. */
  parts: Map<number, { data: Uint8Array; etag: string }>;
}

/** A request the fake saw. */
export interface SeenRequest {
  /** Method. */
  method: string;
  /** URL. */
  url: URL;
  /** Headers, lower-case names. */
  headers: Record<string, string>;
  /** Body bytes. */
  body: Uint8Array;
}

/** Installs `crypto.DigestStream` (workerd's) over Node's hashes, for `Sha256Stream`. */
export function installDigestStream(): void {
  const target = crypto as unknown as { DigestStream?: unknown };
  if (target.DigestStream !== undefined) return;
  class DigestStream extends WritableStream<Uint8Array> {
    readonly digest: Promise<ArrayBuffer>;
    constructor(algorithm: string) {
      const hash = createHash(algorithm.replace("-", "").toLowerCase());
      let done: (value: ArrayBuffer) => void = () => undefined;
      const digest = new Promise<ArrayBuffer>((resolve) => {
        done = resolve;
      });
      super({
        write(chunk) {
          hash.update(chunk);
        },
        close() {
          const out = hash.digest();
          done(out.buffer.slice(out.byteOffset, out.byteOffset + out.byteLength));
        },
      });
      this.digest = digest;
    }
  }
  target.DigestStream = DigestStream;
}

/** Hex SHA-256. */
export function sha256(data: Uint8Array | string): string {
  return createHash("sha256").update(data).digest("hex");
}

/** Quoted hex MD5. */
function md5(data: Uint8Array): string {
  return `"${createHash("md5").update(data).digest("hex")}"`;
}

/** UTF-8 bytes. */
const bytes = (text: string): Uint8Array => new TextEncoder().encode(text);

/** XML-escapes text. */
function esc(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** An XML reply. */
function xml(status: number, body: string, headers: Record<string, string> = {}): Response {
  return new Response(`<?xml version="1.0" encoding="UTF-8"?>${body}`, {
    status,
    headers: { "content-type": "application/xml", ...headers },
  });
}

/** An S3 error reply. */
function s3Error(status: number, code: string, message = code): Response {
  return xml(status, `<Error><Code>${code}</Code><Message>${esc(message)}</Message></Error>`);
}

/** SigV4 encoding of one query part (independent of the guest's). */
function enc(text: string): string {
  return encodeURIComponent(text).replace(
    /[!'()*]/g,
    (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`,
  );
}

/** Concatenates parts. */
function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

/** A Cloudflare API envelope. */
function envelope(status: number, result: unknown, errors: unknown[] = []): Response {
  return new Response(JSON.stringify({ success: status < 400, errors, messages: [], result }), {
    status,
    headers: { "content-type": "application/json" },
  });
}

/** The in-memory services. */
export class FakeR2 {
  /** Objects by full key. */
  readonly objects = new Map<string, FakeObject>();
  /** Uploads by id. */
  readonly uploads = new Map<string, FakeUpload>();
  /** Every request, in order. */
  readonly seen: SeenRequest[] = [];
  /** Statuses to answer the next S3 requests with, before handling them. */
  readonly failures: number[] = [];
  /** Queue messages not leased: body and lease id. */
  queue: { body: string; leaseId: string; leased: boolean }[] = [];
  /** Leases acknowledged. */
  readonly acked: string[] = [];
  /** Leases handed back. */
  readonly retried: string[] = [];
  /** Buckets the account owns. */
  readonly buckets = new Set<string>();
  /** Tokens minted, by id. */
  readonly tokens = new Map<string, { value: string; body: unknown }>();
  /** Accounts the pasted token sees. */
  accounts = [{ id: ACCOUNT, name: "Main" }];
  /** Whether the pasted token may grant the bucket item group. */
  canGrant = true;
  /** The pasted token the setup accepts. */
  readonly pasted = "pasted-token";
  /**
   * Whether `DELETE` ignores `If-Match`. R2 documents no conditional
   * delete, so the fake ignores it unless a test turns this off.
   */
  ignoreDeleteConditions = true;
  /** Runs as a `DELETE` of a full key arrives, before it is judged. */
  beforeDelete: ((fullKey: string) => void) | null = null;
  /** Upload ids handed out. */
  #nextUpload = 1;
  /** Tokens minted. */
  #nextToken = 1;
  /** Clock for modification times. */
  now = Date.UTC(2026, 10, 30, 12, 0, 0);

  /** The fake's `fetch`. */
  readonly fetch = async (input: string, init: RequestInit): Promise<Response> => {
    const url = new URL(input);
    const headers: Record<string, string> = {};
    new Headers(init.headers).forEach((value, name) => {
      headers[name] = value;
    });
    let body: Uint8Array = new Uint8Array(0);
    const sent: unknown = init.body;
    if (sent instanceof Uint8Array) body = sent;
    else if (typeof sent === "string") body = bytes(sent);
    else if (sent !== undefined && sent !== null) throw new Error("unexpected body type");
    const method = (init.method ?? "GET").toUpperCase();
    this.seen.push({ method, url, headers, body });
    if (url.host === "api.cloudflare.com") return this.#api(method, url, headers, body);
    if (url.origin !== ENDPOINT) throw new Error(`no route to ${url.origin}`);
    const failure = this.failures.shift();
    if (failure !== undefined)
      return s3Error(failure, failure === 429 ? "SlowDown" : "InternalError");
    const problem = this.#checkSignature(method, url, headers, body);
    if (problem !== null) return s3Error(403, "SignatureDoesNotMatch", problem);
    return this.#s3(method, url, headers, body);
  };

  /** S3 requests seen, without the API calls. */
  s3Requests(): SeenRequest[] {
    return this.seen.filter((r) => r.url.origin === ENDPOINT);
  }

  /** Puts an object directly. */
  store(
    fullKey: string,
    data: Uint8Array,
    meta: Record<string, string> = {},
    contentType: string | null = null,
  ): FakeObject {
    const object = { data, etag: md5(data), contentType, meta, modified: this.now };
    this.objects.set(fullKey, object);
    return object;
  }

  /**
   * Recomputes the request's signature with Node's crypto.
   *
   * @returns The problem, or `null` when it matches.
   */
  #checkSignature(
    method: string,
    url: URL,
    headers: Record<string, string>,
    body: Uint8Array,
  ): string | null {
    const auth = headers["authorization"] ?? "";
    const match =
      /^AWS4-HMAC-SHA256 Credential=([^/]+)\/(\d{8})\/auto\/s3\/aws4_request, SignedHeaders=([a-z0-9;-]+), Signature=([0-9a-f]{64})$/.exec(
        auth,
      );
    if (match === null) return "no SigV4 authorization";
    const [, keyId, day, signed, signature] = match as unknown as [
      string,
      string,
      string,
      string,
      string,
    ];
    if (keyId !== KEY_ID) return "unknown key";
    const payload = headers["x-amz-content-sha256"];
    if (payload !== sha256(body)) return "payload hash does not match the body";
    const date = headers["x-amz-date"] ?? "";
    if (!date.startsWith(day)) return "date and scope disagree";
    const names = signed.split(";");
    for (const required of ["host", "x-amz-content-sha256", "x-amz-date"]) {
      if (!names.includes(required)) return `${required} is not signed`;
    }
    for (const name of Object.keys(headers)) {
      if (
        (name.startsWith("x-amz-") ||
          name.startsWith("if-") ||
          name === "range" ||
          name === "content-type") &&
        !names.includes(name)
      ) {
        return `${name} is sent but not signed`;
      }
    }
    const values: Record<string, string> = { ...headers, host: url.host };
    const query = [...url.searchParams]
      .map(([k, v]) => [enc(k), enc(v)] as const)
      .sort((a, b) => (a[0] === b[0] ? (a[1] < b[1] ? -1 : 1) : a[0] < b[0] ? -1 : 1))
      .map(([k, v]) => `${k}=${v}`)
      .join("&");
    const canonical = [
      method,
      url.pathname,
      query,
      names.map((n) => `${n}:${(values[n] ?? "").trim()}\n`).join(""),
      signed,
      payload,
    ].join("\n");
    const scope = `${day}/auto/s3/aws4_request`;
    const toSign = `AWS4-HMAC-SHA256\n${date}\n${scope}\n${sha256(canonical)}`;
    let key: Buffer = createHmac("sha256", `AWS4${SECRET}`).update(day).digest();
    for (const part of ["auto", "s3", "aws4_request"])
      key = createHmac("sha256", key).update(part).digest();
    const expected = createHmac("sha256", key).update(toSign).digest("hex");
    return expected === signature ? null : "signature mismatch";
  }

  /** The full key a path names (after the bucket). */
  #keyOf(url: URL): string | null {
    const path = url.pathname;
    const head = `/${BUCKET}`;
    if (path === head) return "";
    if (!path.startsWith(`${head}/`)) return null;
    return decodeURIComponent(path.slice(head.length + 1));
  }

  /** User metadata of a request. */
  #metaOf(headers: Record<string, string>): Record<string, string> {
    const meta: Record<string, string> = {};
    for (const [name, value] of Object.entries(headers)) {
      if (name.startsWith("x-amz-meta-")) meta[name.slice("x-amz-meta-".length)] = value;
    }
    return meta;
  }

  /** The headers an object is described with. */
  #objectHeaders(object: FakeObject): Record<string, string> {
    const out: Record<string, string> = {
      etag: object.etag,
      "last-modified": new Date(object.modified).toUTCString(),
    };
    if (object.contentType !== null) out["content-type"] = object.contentType;
    for (const [name, value] of Object.entries(object.meta)) out[`x-amz-meta-${name}`] = value;
    return out;
  }

  /** Whether a write's conditions hold for what is at the key. */
  #conditionsHold(headers: Record<string, string>, current: FakeObject | undefined): boolean {
    const none = headers["if-none-match"];
    if (none === "*" && current !== undefined) return false;
    const match = headers["if-match"];
    if (match !== undefined && current?.etag !== match) return false;
    return true;
  }

  /** Handles an S3 request. */
  #s3(method: string, url: URL, headers: Record<string, string>, body: Uint8Array): Response {
    const key = this.#keyOf(url);
    if (key === null) return s3Error(404, "NoSuchBucket");
    const params = url.searchParams;
    if (key === "") {
      if (method !== "GET" || params.get("list-type") !== "2")
        return s3Error(400, "InvalidRequest");
      return this.#list(params);
    }
    const current = this.objects.get(key);
    if (params.has("uploads") && method === "POST") {
      const id = `upload-${this.#nextUpload++}`;
      this.uploads.set(id, {
        key,
        contentType: headers["content-type"] ?? null,
        meta: this.#metaOf(headers),
        parts: new Map(),
      });
      return xml(
        200,
        `<InitiateMultipartUploadResult><Bucket>${BUCKET}</Bucket><Key>${esc(key)}</Key><UploadId>${id}</UploadId></InitiateMultipartUploadResult>`,
      );
    }
    const uploadId = params.get("uploadId");
    if (uploadId !== null) {
      const upload = this.uploads.get(uploadId);
      if (upload === undefined || upload.key !== key) return s3Error(404, "NoSuchUpload");
      if (method === "PUT") {
        const number = Number(params.get("partNumber"));
        const copySource = headers["x-amz-copy-source"];
        if (copySource !== undefined) {
          const source = this.objects.get(decodeURIComponent(copySource.slice(BUCKET.length + 2)));
          if (source === undefined) return s3Error(404, "NoSuchKey");
          if (headers["x-amz-copy-source-if-match"] !== source.etag)
            return s3Error(412, "PreconditionFailed");
          const range = /^bytes=(\d+)-(\d+)$/.exec(headers["x-amz-copy-source-range"] ?? "");
          if (range === null) return s3Error(400, "InvalidArgument");
          const data = source.data.slice(Number(range[1]), Number(range[2]) + 1);
          const etag = md5(data);
          upload.parts.set(number, { data, etag });
          return xml(200, `<CopyPartResult><ETag>${etag}</ETag></CopyPartResult>`);
        }
        const etag = md5(body);
        upload.parts.set(number, { data: body, etag });
        return new Response(null, { status: 200, headers: { etag } });
      }
      if (method === "DELETE") {
        this.uploads.delete(uploadId);
        return new Response(null, { status: 204 });
      }
      if (method === "POST") {
        if (!this.#conditionsHold(headers, current)) {
          this.uploads.delete(uploadId);
          return s3Error(412, "PreconditionFailed");
        }
        const listed = [
          ...new TextDecoder()
            .decode(body)
            .matchAll(/<PartNumber>(\d+)<\/PartNumber><ETag>([^<]+)<\/ETag>/g),
        ];
        const parts: Uint8Array[] = [];
        for (const [i, [, number, etag]] of listed.entries()) {
          const part = upload.parts.get(Number(number));
          if (
            Number(number) !== i + 1 ||
            part === undefined ||
            part.etag !== etag?.replace(/&quot;/g, '"')
          ) {
            return s3Error(400, "InvalidPart");
          }
          parts.push(part.data);
        }
        const data = concat(parts);
        const etag = `"${createHash("md5").update(data).digest("hex")}-${parts.length}"`;
        this.objects.set(key, {
          data,
          etag,
          contentType: upload.contentType,
          meta: upload.meta,
          modified: this.now,
        });
        this.uploads.delete(uploadId);
        return xml(
          200,
          `<CompleteMultipartUploadResult><Key>${esc(key)}</Key><ETag>${etag.replace(/"/g, "&quot;")}</ETag></CompleteMultipartUploadResult>`,
        );
      }
    }
    switch (method) {
      case "HEAD": {
        if (current === undefined) return new Response(null, { status: 404 });
        return new Response(null, {
          status: 200,
          headers: {
            ...this.#objectHeaders(current),
            "content-length": String(current.data.length),
          },
        });
      }
      case "GET": {
        if (current === undefined) return s3Error(404, "NoSuchKey");
        if (headers["if-match"] !== undefined && headers["if-match"] !== current.etag)
          return s3Error(412, "PreconditionFailed");
        const range = /^bytes=(\d+)-(\d*)$/.exec(headers["range"] ?? "");
        if (range === null) {
          return new Response(new Uint8Array(current.data), {
            status: 200,
            headers: {
              ...this.#objectHeaders(current),
              "content-length": String(current.data.length),
            },
          });
        }
        const start = Number(range[1]);
        const size = current.data.length;
        if (start >= size) return s3Error(416, "InvalidRange");
        const end = Math.min(range[2] === "" ? size - 1 : Number(range[2]), size - 1);
        const slice = current.data.slice(start, end + 1);
        return new Response(slice, {
          status: 206,
          headers: {
            ...this.#objectHeaders(current),
            "content-length": String(slice.length),
            "content-range": `bytes ${start}-${end}/${size}`,
          },
        });
      }
      case "PUT": {
        const copySource = headers["x-amz-copy-source"];
        if (copySource !== undefined) {
          const source = this.objects.get(decodeURIComponent(copySource.slice(BUCKET.length + 2)));
          if (source === undefined) return s3Error(404, "NoSuchKey");
          if (
            headers["x-amz-copy-source-if-match"] !== undefined &&
            headers["x-amz-copy-source-if-match"] !== source.etag
          ) {
            return s3Error(412, "PreconditionFailed");
          }
          const copy = {
            ...source,
            meta: { ...source.meta },
            etag: md5(source.data),
            modified: this.now,
          };
          this.objects.set(key, copy);
          return xml(
            200,
            `<CopyObjectResult><ETag>${copy.etag.replace(/"/g, "&quot;")}</ETag><LastModified>2026-11-30T12:00:00.000Z</LastModified></CopyObjectResult>`,
          );
        }
        if (!this.#conditionsHold(headers, current)) return s3Error(412, "PreconditionFailed");
        const object = this.store(
          key,
          body,
          this.#metaOf(headers),
          headers["content-type"] ?? null,
        );
        return new Response(null, { status: 200, headers: { etag: object.etag } });
      }
      case "DELETE":
        this.beforeDelete?.(key);
        if (!this.ignoreDeleteConditions && headers["if-match"] !== undefined) {
          const now = this.objects.get(key);
          if (now === undefined) return s3Error(404, "NoSuchKey");
          if (now.etag !== headers["if-match"]) return s3Error(412, "PreconditionFailed");
        }
        this.objects.delete(key);
        return new Response(null, { status: 204 });
      default:
        return s3Error(405, "MethodNotAllowed");
    }
  }

  /** Answers `ListObjectsV2`. */
  #list(params: URLSearchParams): Response {
    const prefix = params.get("prefix") ?? "";
    const max = Number(params.get("max-keys") ?? "1000");
    const token = params.get("continuation-token");
    if (token !== null && !token.startsWith("t:"))
      return s3Error(400, "InvalidArgument", "bad token");
    const after = token === null ? "" : Buffer.from(token.slice(2), "base64").toString("utf8");
    const keys = [...this.objects.keys()].filter((k) => k.startsWith(prefix) && k > after).sort();
    const page = keys.slice(0, max);
    const truncated = keys.length > max;
    const contents = page
      .map((k) => {
        const o = this.objects.get(k) as FakeObject;
        return `<Contents><Key>${esc(k)}</Key><LastModified>${new Date(o.modified).toISOString()}</LastModified><ETag>${o.etag.replace(/"/g, "&quot;")}</ETag><Size>${o.data.length}</Size><StorageClass>STANDARD</StorageClass></Contents>`;
      })
      .join("");
    const next = truncated
      ? `<NextContinuationToken>t:${Buffer.from(page[page.length - 1] ?? "").toString("base64")}</NextContinuationToken>`
      : "";
    return xml(
      200,
      `<ListBucketResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Name>${BUCKET}</Name><Prefix>${esc(prefix)}</Prefix><KeyCount>${page.length}</KeyCount><MaxKeys>${max}</MaxKeys><IsTruncated>${truncated}</IsTruncated>${next}${contents}</ListBucketResult>`,
    );
  }

  /** Handles a Cloudflare API call. */
  #api(method: string, url: URL, headers: Record<string, string>, body: Uint8Array): Response {
    const path = url.pathname.replace(/^\/client\/v4/, "");
    const token = (headers["authorization"] ?? "").replace(/^Bearer /, "");
    const json = (): Record<string, unknown> =>
      JSON.parse(new TextDecoder().decode(body)) as Record<string, unknown>;
    const queuePath = `/accounts/${ACCOUNT}/queues/${QUEUE}/messages`;
    if (path.startsWith(queuePath)) {
      if (token !== QUEUE_TOKEN)
        return envelope(401, null, [{ code: 10000, message: "Authentication error" }]);
      if (path === `${queuePath}/pull` && method === "POST") {
        const request = json();
        const size = Number(request["batch_size"]);
        const out = this.queue.filter((m) => !m.leased).slice(0, size);
        for (const m of out) m.leased = true;
        return envelope(200, {
          messages: out.map((m) => ({
            body: m.body,
            lease_id: m.leaseId,
            id: m.leaseId,
            attempts: 1,
          })),
        });
      }
      if (path === `${queuePath}/ack` && method === "POST") {
        const request = json() as { acks: { lease_id: string }[]; retries: { lease_id: string }[] };
        for (const { lease_id } of request.acks) {
          this.acked.push(lease_id);
          this.queue = this.queue.filter((m) => m.leaseId !== lease_id);
        }
        for (const { lease_id } of request.retries) {
          this.retried.push(lease_id);
          for (const m of this.queue) if (m.leaseId === lease_id) m.leased = false;
        }
        return envelope(200, {
          ackCount: request.acks.length,
          retryCount: request.retries.length,
          warnings: [],
        });
      }
      return envelope(404, null, [{ code: 7003, message: "No route" }]);
    }
    if (token !== this.pasted)
      return envelope(401, null, [{ code: 10000, message: "Authentication error" }]);
    if (path === "/accounts" && method === "GET") return envelope(200, this.accounts);
    const account = `/accounts/${ACCOUNT}`;
    if (path === `${account}/r2/buckets` && method === "POST") {
      const name = String(json()["name"]);
      if (this.buckets.has(name)) {
        return envelope(409, null, [
          {
            code: 10004,
            message: "The bucket you tried to create already exists, and you own it.",
          },
        ]);
      }
      this.buckets.add(name);
      return envelope(200, { name, jurisdiction: headers["cf-r2-jurisdiction"] ?? "default" });
    }
    if (path === `${account}/tokens/permission_groups` && method === "GET") {
      const name = url.searchParams.get("name");
      return envelope(200, this.canGrant ? [{ id: "c".repeat(32), name, scopes: [] }] : []);
    }
    if (path === `${account}/tokens` && method === "POST") {
      const id = String(this.#nextToken++).padStart(32, "0");
      const value = `minted-value-${id}`;
      this.tokens.set(id, { value, body: json() });
      return envelope(200, { id, value, name: "Bookclerk" });
    }
    const deleted = /^\/accounts\/[0-9a-f]{32}\/tokens\/([0-9a-f]{32})$/.exec(path);
    if (deleted !== null && method === "DELETE") {
      const id = deleted[1] as string;
      if (!this.tokens.delete(id))
        return envelope(404, null, [{ code: 1003, message: "Token not found" }]);
      return envelope(200, { id });
    }
    return envelope(404, null, [{ code: 7003, message: "No route" }]);
  }
}
