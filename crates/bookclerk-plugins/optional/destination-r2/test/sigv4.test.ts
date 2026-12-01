/**
 * SigV4 against the four worked examples in Amazon's S3 documentation
 * ("Signature Calculations for the Authorization Header"), plus the
 * encoding rules the store relies on.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import "./sdk.ts";

const { EMPTY_SHA256, amzDate, canonicalQuery, objectPath, signRequest, uriEncode } =
  await import("@bookclerk/bucket-store/sigv4");

/** The documentation's example key. */
const CREDENTIALS = {
  accessKeyId: "AKIAIOSFODNN7EXAMPLE",
  secretAccessKey: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
};
/** When the examples are signed. */
const NOW = new Date(Date.UTC(2013, 4, 24, 0, 0, 0));

/** The signature in an authorization header. */
function signatureOf(headers: Record<string, string>): string {
  return /Signature=([0-9a-f]{64})$/.exec(headers["authorization"] ?? "")?.[1] ?? "";
}

test("GET object with a range", async () => {
  const headers = await signRequest(
    {
      method: "GET",
      url: new URL("https://examplebucket.s3.amazonaws.com/test.txt"),
      headers: { Range: "bytes=0-9" },
      payloadSha256: EMPTY_SHA256,
      region: "us-east-1",
      now: NOW,
    },
    CREDENTIALS,
  );
  assert.equal(
    signatureOf(headers),
    "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
  );
  assert.match(
    headers["authorization"] ?? "",
    /^AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE\/20130524\/us-east-1\/s3\/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, /,
  );
  assert.equal(headers["x-amz-date"], "20130524T000000Z");
  assert.equal(headers["host"], undefined, "the runtime sets host from the URL");
});

test("PUT object with a reserved character in the key", async () => {
  const headers = await signRequest(
    {
      method: "PUT",
      url: new URL(
        `https://examplebucket.s3.amazonaws.com${objectPath("", "test$file.text").slice(1)}`,
      ),
      headers: {
        Date: "Fri, 24 May 2013 00:00:00 GMT",
        "x-amz-storage-class": "REDUCED_REDUNDANCY",
      },
      payloadSha256: "44ce7dd67c959e0d3524ffac1771dfbba87d2b6b4b4e99e42034a8b803f8b072",
      region: "us-east-1",
      now: NOW,
    },
    CREDENTIALS,
  );
  assert.equal(
    signatureOf(headers),
    "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd",
  );
});

test("GET a bucket subresource", async () => {
  const headers = await signRequest(
    {
      method: "GET",
      url: new URL("https://examplebucket.s3.amazonaws.com/?lifecycle"),
      headers: {},
      payloadSha256: EMPTY_SHA256,
      region: "us-east-1",
      now: NOW,
    },
    CREDENTIALS,
  );
  assert.equal(
    signatureOf(headers),
    "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
  );
});

test("GET a bucket listing with query parameters", async () => {
  const headers = await signRequest(
    {
      method: "GET",
      url: new URL("https://examplebucket.s3.amazonaws.com/?max-keys=2&prefix=J"),
      headers: {},
      payloadSha256: EMPTY_SHA256,
      region: "us-east-1",
      now: NOW,
    },
    CREDENTIALS,
  );
  assert.equal(
    signatureOf(headers),
    "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
  );
});

test("encoding keeps unreserved characters and slashes in paths only", () => {
  assert.equal(uriEncode("a b/c~d_e.f-g", true), "a%20b/c~d_e.f-g");
  assert.equal(uriEncode("a/b", false), "a%2Fb");
  assert.equal(uriEncode("é+*", false), "%C3%A9%2B%2A");
  assert.equal(objectPath("books", ""), "/books");
  assert.equal(objectPath("books", "library/a b#?.m4b"), "/books/library/a%20b%23%3F.m4b");
  const url = new URL("https://h/?b=2&a=x y&a=1&uploads=");
  assert.equal(canonicalQuery(url), "a=1&a=x%20y&b=2&uploads=");
  assert.equal(amzDate(new Date(Date.UTC(2026, 10, 30, 1, 2, 3, 456))), "20261130T010203Z");
});
