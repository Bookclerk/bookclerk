/**
 * An in-memory Amazon S3: the bucket's S3 API (path and virtual-hosted
 * style, SigV4 with an optional session token checked by an independent
 * implementation over Node's crypto), the SQS JSON API, and the EC2 and
 * ECS credential endpoints. Its `fetch` stands in for the isolate's.
 */

import { createHash, createHmac } from "node:crypto";

/** The fake region. */
export const REGION = "us-east-1";
/** The fake bucket. */
export const BUCKET = "books";
/** The S3 endpoint origin (path style). */
export const ENDPOINT = `https://s3.${REGION}.amazonaws.com`;
/** The bucket's virtual-hosted origin. */
export const VIRTUAL = `https://${BUCKET}.s3.${REGION}.amazonaws.com`;
/** A custom (S3-compatible) endpoint on the operator's network. */
export const CUSTOM = "http://minio.lan:9000";
/** The access key the fake accepts. */
export const KEY_ID = "AKIAFAKEFAKEFAKE0001";
/** Its secret. */
export const SECRET = "s".repeat(40);
/** The SQS origin. */
export const SQS = `https://sqs.${REGION}.amazonaws.com`;
/** The notification queue. */
export const QUEUE_URL = `${SQS}/123456789012/books-events`;
/** The EC2 instance metadata origin. */
export const IMDS = "http://169.254.169.254";
/** The ECS container credentials origin. */
export const ECS = "http://169.254.170.2";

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

/** The in-memory services. */
export class FakeS3 {
  /** Objects by full key. */
  readonly objects = new Map<string, FakeObject>();
  /** Uploads by id. */
  readonly uploads = new Map<string, FakeUpload>();
  /** Every request, in order. */
  readonly seen: SeenRequest[] = [];
  /** Statuses to answer the next S3 requests with, before handling them. */
  readonly failures: number[] = [];
  /** Queue messages: body, receipt handle and whether one is leased. */
  queue: { body: string; receipt: string; leased: boolean }[] = [];
  /** Receipts deleted. */
  readonly acked: string[] = [];
  /** Receipts made visible again. */
  readonly retried: string[] = [];
  /** The session token requests must carry, or `null` for a long-term key. */
  sessionToken: string | null = null;
  /** The access key requests must be signed with. */
  keyId = KEY_ID;
  /** Its secret. */
  secret = SECRET;
  /** Whether write conditions are accepted and ignored (a lax S3 clone). */
  ignoreConditions = false;
  /** The instance role IMDS lists, or `null` for none. */
  role: string | null = "bookclerk-role";
  /** The credentials JSON IMDS and ECS answer with. */
  instanceCredentials: Record<string, unknown> = {};
  /** The ECS authorization token required, or `null`. */
  ecsToken: string | null = null;
  /**
   * Whether `DELETE` ignores `If-Match`, as many S3-compatible stores do
   * even when they enforce write conditions.
   */
  ignoreDeleteConditions = false;
  /** Runs as a `DELETE` of a full key arrives, before it is judged. */
  beforeDelete: ((fullKey: string) => void) | null = null;
  /** Upload ids handed out. */
  #nextUpload = 1;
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
    if (url.origin === SQS) return this.#sqs(headers, body);
    if (url.origin === IMDS || url.origin === ECS) return this.#metadata(method, url, headers);
    if (url.origin !== ENDPOINT && url.origin !== VIRTUAL && url.origin !== CUSTOM) {
      throw new Error(`no route to ${url.origin}`);
    }
    const failure = this.failures.shift();
    if (failure !== undefined)
      return s3Error(failure, failure === 429 ? "SlowDown" : "InternalError");
    const problem = this.#checkSignature(method, url, headers, body, "s3");
    if (problem !== null) return s3Error(403, "SignatureDoesNotMatch", problem);
    return this.#s3(method, url, headers, body);
  };

  /** S3 requests seen, without the API calls. */
  s3Requests(): SeenRequest[] {
    return this.seen.filter(
      (r) => r.url.origin === ENDPOINT || r.url.origin === VIRTUAL || r.url.origin === CUSTOM,
    );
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
    service: string,
  ): string | null {
    const auth = headers["authorization"] ?? "";
    const match = new RegExp(
      `^AWS4-HMAC-SHA256 Credential=([^/]+)/(\\d{8})/${REGION}/${service}/aws4_request, SignedHeaders=([a-z0-9;-]+), Signature=([0-9a-f]{64})$`,
    ).exec(auth);
    if (match === null) return "no SigV4 authorization";
    const [, keyId, day, signed, signature] = match as unknown as [
      string,
      string,
      string,
      string,
      string,
    ];
    if (keyId !== this.keyId) return "unknown key";
    if (this.sessionToken !== null && headers["x-amz-security-token"] !== this.sessionToken) {
      return "missing or wrong session token";
    }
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
    const scope = `${day}/${REGION}/${service}/aws4_request`;
    const toSign = `AWS4-HMAC-SHA256\n${date}\n${scope}\n${sha256(canonical)}`;
    let key: Buffer = createHmac("sha256", `AWS4${this.secret}`).update(day).digest();
    for (const part of [REGION, service, "aws4_request"])
      key = createHmac("sha256", key).update(part).digest();
    const expected = createHmac("sha256", key).update(toSign).digest("hex");
    return expected === signature ? null : "signature mismatch";
  }

  /** The full key a path names (after the bucket). */
  #keyOf(url: URL): string | null {
    const path = url.pathname;
    if (url.origin === VIRTUAL) return path === "/" ? "" : decodeURIComponent(path.slice(1));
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
    if (this.ignoreConditions) return true;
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

  /** Handles an SQS JSON call. */
  #sqs(headers: Record<string, string>, body: Uint8Array): Response {
    const problem = this.#checkSignature("POST", new URL(`${SQS}/`), headers, body, "sqs");
    const reply = (status: number, value: unknown): Response =>
      new Response(JSON.stringify(value), {
        status,
        headers: { "content-type": "application/x-amz-json-1.0" },
      });
    if (problem !== null) {
      return reply(403, {
        __type: "com.amazonaws.sqs#InvalidSignatureException",
        message: problem,
      });
    }
    const request = JSON.parse(new TextDecoder().decode(body)) as Record<string, unknown>;
    if (request["QueueUrl"] !== QUEUE_URL) {
      return reply(400, {
        __type: "com.amazonaws.sqs#QueueDoesNotExist",
        message: "The specified queue does not exist.",
      });
    }
    const entries = (request["Entries"] ?? []) as { Id: string; ReceiptHandle: string }[];
    switch (headers["x-amz-target"]) {
      case "AmazonSQS.ReceiveMessage": {
        const max = Number(request["MaxNumberOfMessages"]);
        const out = this.queue.filter((m) => !m.leased).slice(0, max);
        for (const m of out) m.leased = true;
        if (out.length === 0) return reply(200, {});
        return reply(200, {
          Messages: out.map((m) => ({
            MessageId: m.receipt,
            ReceiptHandle: m.receipt,
            Body: m.body,
          })),
        });
      }
      case "AmazonSQS.DeleteMessageBatch":
        for (const { ReceiptHandle } of entries) {
          this.acked.push(ReceiptHandle);
          this.queue = this.queue.filter((m) => m.receipt !== ReceiptHandle);
        }
        return reply(200, { Successful: entries.map((e) => ({ Id: e.Id })), Failed: [] });
      case "AmazonSQS.ChangeMessageVisibilityBatch":
        for (const { ReceiptHandle } of entries) {
          this.retried.push(ReceiptHandle);
          for (const m of this.queue) if (m.receipt === ReceiptHandle) m.leased = false;
        }
        return reply(200, { Successful: entries.map((e) => ({ Id: e.Id })), Failed: [] });
      default:
        return reply(400, { __type: "com.amazonaws.sqs#InvalidAction", message: "unknown action" });
    }
  }

  /** Handles an IMDSv2 or ECS credentials call. */
  #metadata(method: string, url: URL, headers: Record<string, string>): Response {
    const text = (status: number, body: string): Response => new Response(body, { status });
    if (url.origin === ECS) {
      if (this.ecsToken !== null && headers["authorization"] !== this.ecsToken) {
        return text(403, "forbidden");
      }
      return new Response(JSON.stringify(this.instanceCredentials), { status: 200 });
    }
    if (url.pathname === "/latest/api/token") {
      if (method !== "PUT" || headers["x-aws-ec2-metadata-token-ttl-seconds"] === undefined) {
        return text(400, "bad token request");
      }
      return text(200, "imds-session-token");
    }
    if (headers["x-aws-ec2-metadata-token"] !== "imds-session-token") return text(401, "");
    const base = "/latest/meta-data/iam/security-credentials/";
    if (url.pathname === base) {
      return this.role === null ? text(404, "") : text(200, `${this.role}\n`);
    }
    if (this.role !== null && url.pathname === `${base}${this.role}`) {
      return new Response(JSON.stringify(this.instanceCredentials), { status: 200 });
    }
    return text(404, "");
  }
}
