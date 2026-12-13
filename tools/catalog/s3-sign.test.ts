// SigV4 signing, checked against the worked examples in Amazon's S3
// documentation ("Signature Calculations for the Authorization Header").

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { amzDate, EMPTY_SHA256, s3Encode, s3Path, signS3 } from "./s3-sign.ts";

/** The documentation's example key pair. */
const credentials = {
  keyId: "AKIAIOSFODNN7EXAMPLE",
  secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
};

/** The documentation's request time, 2013-05-24 00:00:00 UTC. */
const time = Date.UTC(2013, 4, 24);

describe("SigV4", () => {
  it("signs the GET Object example", async () => {
    const headers = await signS3(
      {
        method: "GET",
        host: "examplebucket.s3.amazonaws.com",
        path: "/test.txt",
        headers: { range: "bytes=0-9" },
      },
      credentials,
      "us-east-1",
      time,
    );
    assert.equal(headers["x-amz-content-sha256"], EMPTY_SHA256);
    assert.equal(headers["x-amz-date"], "20130524T000000Z");
    assert.equal(headers["range"], "bytes=0-9");
    assert.equal(headers["host"], undefined);
    assert.equal(
      headers["authorization"],
      "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
    );
  });

  it("signs the GET Bucket (list objects) example", async () => {
    const headers = await signS3(
      {
        method: "GET",
        host: "examplebucket.s3.amazonaws.com",
        path: "/",
        query: { "max-keys": "2", prefix: "J" },
      },
      credentials,
      "us-east-1",
      time,
    );
    assert.match(
      headers["authorization"] ?? "",
      /Signature=34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7$/,
    );
  });

  it("encodes paths and query parts", () => {
    assert.equal(s3Encode("a b/c~d+é", true), "a%20b/c~d%2B%C3%A9");
    assert.equal(s3Encode("a/b", false), "a%2Fb");
    assert.equal(s3Path("bucket", "index/ol-1/0a3.parquet"), "/bucket/index/ol-1/0a3.parquet");
    assert.equal(amzDate(time), "20130524T000000Z");
  });
});
