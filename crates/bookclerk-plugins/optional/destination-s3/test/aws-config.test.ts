/**
 * The AWS credential readers: the shared files, profile resolution, and
 * the instance credentials JSON.
 */

import assert from "node:assert/strict";
import { test } from "node:test";

import "./sdk.ts";

const {
  AwsConfigError,
  MAX_INI_BYTES,
  MAX_INI_KEYS,
  MAX_INI_SECTIONS,
  MAX_INSTANCE_REPLY_BYTES,
  checkedKey,
  isProfileName,
  parseIni,
  parseInstanceCredentials,
  parseRoleList,
  resolveProfile,
} = await import("@bookclerk/bucket-store/aws-config");

/** Asserts a call throws an `AwsConfigError` of `kind`. */
function throwsKind(run: () => unknown, kind: string): void {
  assert.throws(run, (err: unknown) => {
    assert.ok(err instanceof AwsConfigError, String(err));
    assert.equal(err.kind, kind, err.message);
    return true;
  });
}

const bytes = (text: string): Uint8Array => new TextEncoder().encode(text);

test("a role profile is refused even with static keys beside it", () => {
  const credentials = parseIni(
    "[work]\naws_access_key_id = AKIABASE0000000001\naws_secret_access_key = base",
  );
  const config = parseIni(
    "[profile work]\nrole_arn = arn:aws:iam::1:role/r\nsource_profile = base",
  );
  assert.equal(resolveProfile(credentials, config, "work").kind, "unsupported");
  const processed = parseIni(
    "[profile p]\naws_access_key_id = AKIABASE0000000001\naws_secret_access_key = s\ncredential_process = x",
  );
  assert.equal(
    resolveProfile(null, processed, "p").kind,
    "key",
    "static keys come before a process",
  );
});

test("keys indented under their section are ordinary keys", () => {
  const file = parseIni(
    [
      "[default]",
      "  aws_access_key_id = AKIAINDENTED000001",
      "  aws_secret_access_key = indented",
      "  s3 =",
      "    addressing_style = path",
      "  region = eu-west-1",
    ].join("\n"),
  );
  const def = file.get("default");
  assert.equal(def?.get("aws_access_key_id"), "AKIAINDENTED000001");
  assert.equal(def?.get("aws_secret_access_key"), "indented");
  assert.equal(def?.has("addressing_style"), false, "deeper lines still continue the key");
  assert.equal(def?.get("region"), "eu-west-1");
  assert.equal(resolveProfile(file, null, "default").kind, "key");
});

test("the shared files read as the AWS SDKs read them", () => {
  const file = parseIni(
    [
      "# leading comment",
      "ignored = before any section",
      "[default]",
      "aws_access_key_id = AKIADEFAULT0000001",
      "AWS_Secret_Access_Key=secret#with;marks ; trailing comment",
      "",
      "[profile  work]",
      "region = eu-west-1",
      "s3 =",
      "  addressing_style = path",
      "[default]",
      "aws_session_token = tok",
      "﻿; bom comment",
    ].join("\r\n"),
  );
  assert.deepEqual([...file.keys()], ["default", "profile work"]);
  const def = file.get("default");
  assert.equal(def?.get("aws_access_key_id"), "AKIADEFAULT0000001");
  assert.equal(def?.get("aws_secret_access_key"), "secret#with;marks");
  assert.equal(def?.get("aws_session_token"), "tok", "a repeated section adds to the first");
  assert.equal(file.get("profile work")?.get("s3"), "", "nested blocks are dropped");
  assert.equal(file.get("profile work")?.has("addressing_style"), false);
});

test("broken and oversized files are refused", () => {
  throwsKind(() => parseIni("[open"), "malformed");
  throwsKind(() => parseIni("[a] junk"), "malformed");
  throwsKind(() => parseIni("[]"), "malformed");
  throwsKind(() => parseIni("[a]\nno equals"), "malformed");
  throwsKind(() => parseIni("[a]\n= value"), "malformed");
  throwsKind(() => parseIni("x".repeat(MAX_INI_BYTES + 1)), "too_large");
  const sections = Array.from({ length: MAX_INI_SECTIONS + 1 }, (_, i) => `[s${i}]`).join("\n");
  throwsKind(() => parseIni(sections), "too_large");
  const keys = Array.from({ length: MAX_INI_KEYS + 1 }, (_, i) => `k${i} = v`).join("\n");
  throwsKind(() => parseIni(`[a]\n${keys}`), "too_large");
  assert.equal(parseIni("[a] # fine\nk = v").get("a")?.get("k"), "v");
});

test("a profile takes the credentials file first, then the config file", () => {
  const credentials = parseIni(
    "[work]\naws_access_key_id = AKIAWORK0000000001\naws_secret_access_key = from-credentials",
  );
  const config = parseIni(
    [
      "[profile work]",
      "aws_secret_access_key = from-config",
      "aws_session_token = session",
      "[default]",
      "aws_access_key_id = AKIACONFIGDEFAULT1",
      "aws_secret_access_key = config-default",
      "[profile role]",
      "role_arn = arn:aws:iam::123456789012:role/x",
      "source_profile = work",
      "[profile sso]",
      "sso_session = corp",
      "[profile proc]",
      "credential_process = /bin/creds",
      "[profile web]",
      "web_identity_token_file = /t",
      "[profile empty]",
      "region = us-east-1",
      "[profile half]",
      "aws_access_key_id = AKIAHALF0000000001",
    ].join("\n"),
  );
  assert.deepEqual(resolveProfile(credentials, config, "work"), {
    kind: "key",
    key: {
      accessKeyId: "AKIAWORK0000000001",
      secretAccessKey: "from-credentials",
      sessionToken: "session",
    },
  });
  assert.deepEqual(resolveProfile(null, config, "default"), {
    kind: "key",
    key: { accessKeyId: "AKIACONFIGDEFAULT1", secretAccessKey: "config-default" },
  });
  assert.deepEqual(
    resolveProfile(
      null,
      parseIni("[profile default]\naws_access_key_id=A1\naws_secret_access_key=s"),
      "default",
    ).kind,
    "key",
  );
  assert.equal(resolveProfile(credentials, config, "role").kind, "unsupported");
  assert.match(JSON.stringify(resolveProfile(null, config, "sso")), /SSO/);
  assert.match(JSON.stringify(resolveProfile(null, config, "proc")), /credential_process/);
  assert.match(JSON.stringify(resolveProfile(null, config, "web")), /web identity/);
  assert.deepEqual(resolveProfile(null, config, "empty"), { kind: "noKey" });
  assert.deepEqual(resolveProfile(credentials, config, "absent"), { kind: "missing" });
  assert.deepEqual(resolveProfile(null, null, "default"), { kind: "missing" });
  throwsKind(() => resolveProfile(null, config, "half"), "malformed");
  throwsKind(
    () =>
      resolveProfile(
        parseIni("[x]\naws_access_key_id = has space\naws_secret_access_key = s"),
        null,
        "x",
      ),
    "bad_key",
  );
});

test("keys are checked before they are signed with", () => {
  assert.deepEqual(checkedKey("AKIA1", "s", ""), { accessKeyId: "AKIA1", secretAccessKey: "s" });
  throwsKind(() => checkedKey("", "s", undefined), "bad_key");
  throwsKind(() => checkedKey("A".repeat(129), "s", undefined), "bad_key");
  throwsKind(() => checkedKey("A", "s".repeat(257), undefined), "bad_key");
  throwsKind(() => checkedKey("A", "s", "tok\nen"), "bad_key");
  assert.equal(isProfileName("work"), true);
  assert.equal(isProfileName(" work"), false);
  assert.equal(isProfileName("a]b"), false);
  assert.equal(isProfileName(""), false);
});

test("instance credentials JSON is read with its expiry", () => {
  const good = {
    Code: "Success",
    AccessKeyId: "ASIAINSTANCE000001",
    SecretAccessKey: "instance-secret",
    Token: "instance-token",
    Expiration: "2026-11-30T18:00:00Z",
  };
  assert.deepEqual(parseInstanceCredentials(bytes(JSON.stringify(good))), {
    accessKeyId: "ASIAINSTANCE000001",
    secretAccessKey: "instance-secret",
    sessionToken: "instance-token",
    expiresAtMs: Date.UTC(2026, 10, 30, 18),
  });
  const { Code: _code, ...ecs } = good;
  assert.equal(parseInstanceCredentials(bytes(JSON.stringify(ecs))).accessKeyId, good.AccessKeyId);
  throwsKind(() => parseInstanceCredentials(bytes("{")), "malformed");
  throwsKind(() => parseInstanceCredentials(new Uint8Array([0xff])), "malformed");
  throwsKind(() => parseInstanceCredentials(bytes("[]")), "malformed");
  throwsKind(
    () => parseInstanceCredentials(bytes(JSON.stringify({ ...good, Code: "Failed" }))),
    "malformed",
  );
  throwsKind(
    () => parseInstanceCredentials(bytes(JSON.stringify({ ...good, Code: 1 }))),
    "malformed",
  );
  throwsKind(
    () => parseInstanceCredentials(bytes(JSON.stringify({ ...good, Token: 1 }))),
    "malformed",
  );
  throwsKind(
    () => parseInstanceCredentials(bytes(JSON.stringify({ ...good, Expiration: "soon" }))),
    "malformed",
  );
  throwsKind(
    () => parseInstanceCredentials(new Uint8Array(MAX_INSTANCE_REPLY_BYTES + 1)),
    "too_large",
  );
});

test("the instance's role comes from the first listed line", () => {
  assert.equal(parseRoleList("\nmy-role\nother\n"), "my-role");
  throwsKind(() => parseRoleList(""), "malformed");
  throwsKind(() => parseRoleList("bad role"), "malformed");
  throwsKind(() => parseRoleList("x".repeat(MAX_INSTANCE_REPLY_BYTES + 1)), "too_large");
});
