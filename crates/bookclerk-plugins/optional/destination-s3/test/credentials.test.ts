/**
 * The credential chain: which source wins, refreshing temporary keys, and
 * the errors an operator sees for a broken or missing source.
 */

import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";

import { PluginError } from "./sdk.ts";
import { FakeS3 } from "./fake-s3.ts";

const { credentialChain, containerCredentialsUrl, REFRESH_BEFORE_MS } =
  await import("@bookclerk/bucket-store/aws-credentials");

let s3: FakeS3;

beforeEach(() => {
  s3 = new FakeS3();
  s3.instanceCredentials = {
    Code: "Success",
    AccessKeyId: "ASIAINSTANCE000001",
    SecretAccessKey: "instance-secret",
    Token: "instance-token",
    Expiration: "2026-11-30T18:00:00Z",
  };
});

/** Chain inputs with nothing set. */
function inputs(
  over: {
    secrets?: Record<string, string>;
    hostEnv?: Record<string, string>;
    hostFiles?: Record<string, string>;
    now?: () => number;
  } = {},
): Parameters<typeof credentialChain>[0] {
  return {
    secrets: over.secrets ?? {},
    hostEnv: over.hostEnv ?? {},
    hostFiles: over.hostFiles ?? {},
    fetch: s3.fetch,
    label: "s3 destination",
    ...(over.now === undefined ? {} : { now: over.now }),
  };
}

/** Asserts a call throws a plugin error code. */
function throwsWith(run: () => unknown, code: string, match: RegExp): void {
  assert.throws(run, (err: unknown) => {
    assert.ok(err instanceof PluginError, String(err));
    assert.equal(err.code, code, err.message);
    assert.match(err.message, match);
    return true;
  });
}

/** Asserts a promise rejects with a plugin error code. */
async function rejectsWith(promise: Promise<unknown>, code: string, match: RegExp): Promise<void> {
  await assert.rejects(promise, (err: unknown) => {
    assert.ok(err instanceof PluginError, String(err));
    assert.equal(err.code, code, err.message);
    assert.match(err.message, match);
    return true;
  });
}

const FILES = {
  "~/.aws/credentials":
    "[default]\naws_access_key_id = AKIAFILEDEFAULT001\naws_secret_access_key = file-secret\n" +
    "[work]\naws_access_key_id = AKIAFILEWORK000001\naws_secret_access_key = work-secret\n",
  "~/.aws/config": "[profile role]\nrole_arn = arn:aws:iam::123456789012:role/x\n",
};

test("the destination's own key wins over everything the host shares", async () => {
  const chain = credentialChain(
    inputs({
      secrets: {
        access_key_id: " AKIAOWN00000000001 ",
        secret_access_key: "own",
        session_token: "t",
      },
      hostEnv: { AWS_ACCESS_KEY_ID: "AKIAENV00000000001", AWS_SECRET_ACCESS_KEY: "env" },
      hostFiles: FILES,
    }),
  );
  assert.deepEqual(await chain(), {
    accessKeyId: "AKIAOWN00000000001",
    secretAccessKey: "own",
    sessionToken: "t",
  });
  assert.equal(s3.seen.length, 0);
  throwsWith(
    () => credentialChain(inputs({ secrets: { access_key_id: "AKIAOWN00000000001" } })),
    "invalid_params",
    /both/,
  );
  throwsWith(
    () => credentialChain(inputs({ secrets: { access_key_id: "bad id", secret_access_key: "s" } })),
    "invalid_params",
    /access key/,
  );
});

test("host variables come next, then the profile in the shared files", async () => {
  const fromEnv = credentialChain(
    inputs({
      hostEnv: {
        AWS_ACCESS_KEY_ID: "AKIAENV00000000001",
        AWS_SECRET_ACCESS_KEY: "env",
        AWS_SESSION_TOKEN: "env-token",
      },
      hostFiles: FILES,
    }),
  );
  assert.equal((await fromEnv()).sessionToken, "env-token");
  const fromDefault = credentialChain(inputs({ hostFiles: FILES }));
  assert.equal((await fromDefault()).accessKeyId, "AKIAFILEDEFAULT001");
  const fromNamed = credentialChain(inputs({ hostEnv: { AWS_PROFILE: "work" }, hostFiles: FILES }));
  assert.equal((await fromNamed()).secretAccessKey, "work-secret");
  assert.equal(s3.seen.length, 0, "no metadata call while a file answers");
});

test("a named profile must exist and must hold keys this guest can use", () => {
  throwsWith(
    () => credentialChain(inputs({ hostEnv: { AWS_PROFILE: "gone" }, hostFiles: FILES })),
    "invalid_params",
    /AWS_PROFILE names gone/,
  );
  throwsWith(
    () => credentialChain(inputs({ hostEnv: { AWS_PROFILE: "role" }, hostFiles: FILES })),
    "invalid_params",
    /assuming a role/,
  );
  throwsWith(
    () => credentialChain(inputs({ hostEnv: { AWS_PROFILE: "a]b" } })),
    "invalid_params",
    /not a profile name/,
  );
  throwsWith(
    () => credentialChain(inputs({ hostFiles: { "~/.aws/credentials": "[open" } })),
    "invalid_params",
    /~\/\.aws\/credentials/,
  );
  throwsWith(
    () =>
      credentialChain(
        inputs({ hostFiles: { "~/.aws/credentials": "[default]\naws_access_key_id = AKIAX" } }),
      ),
    "invalid_params",
    /only one of/,
  );
});

test("the instance role is fetched over IMDSv2 and refreshed before it expires", async () => {
  let now = Date.UTC(2026, 10, 30, 12);
  const chain = credentialChain(inputs({ now: () => now }));
  assert.equal(s3.seen.length, 0, "nothing is fetched until the first request");
  const [first, second] = await Promise.all([chain(), chain()]);
  assert.deepEqual(first, {
    accessKeyId: "ASIAINSTANCE000001",
    secretAccessKey: "instance-secret",
    sessionToken: "instance-token",
  });
  assert.deepEqual(second, first);
  const calls = s3.seen.map((r) => `${r.method} ${r.url.pathname}`);
  assert.deepEqual(calls, [
    "PUT /latest/api/token",
    "GET /latest/meta-data/iam/security-credentials/",
    "GET /latest/meta-data/iam/security-credentials/bookclerk-role",
  ]);
  await chain();
  assert.equal(s3.seen.length, 3, "a fresh key is reused");
  now = Date.UTC(2026, 10, 30, 18) - REFRESH_BEFORE_MS + 1;
  s3.instanceCredentials = { ...s3.instanceCredentials, AccessKeyId: "ASIAROTATED0000001" };
  assert.equal((await chain()).accessKeyId, "ASIAROTATED0000001");
  assert.equal(s3.seen.length, 6);
});

test("a region-only default profile still reaches the instance role", async () => {
  const chain = credentialChain(
    inputs({ hostFiles: { "~/.aws/config": "[default]\nregion = eu-west-1\n" } }),
  );
  assert.equal((await chain()).accessKeyId, "ASIAINSTANCE000001");
  throwsWith(
    () =>
      credentialChain(
        inputs({
          hostEnv: { AWS_PROFILE: "prod" },
          hostFiles: { "~/.aws/config": "[profile prod]\nregion = eu-west-1\n" },
        }),
      ),
    "invalid_params",
    /profile prod has no access key/,
  );
});

test("instance metadata failures say what to set", async () => {
  s3.role = null;
  await rejectsWith(credentialChain(inputs())(), "invalid_params", /no IAM role/);
  const unreachable = credentialChain({
    ...inputs(),
    fetch: () => Promise.reject(new Error("denied by the egress policy")),
  });
  await rejectsWith(unreachable(), "invalid_params", /set an access key.*denied/);
  s3.role = "bookclerk-role";
  s3.instanceCredentials = { Code: "Failed" };
  await rejectsWith(credentialChain(inputs())(), "unavailable", /says Failed/);
  const garbledRole = credentialChain({
    ...inputs(),
    fetch: (url, init) =>
      url.endsWith("/security-credentials/")
        ? Promise.resolve(new Response("bad role!", { status: 200 }))
        : s3.fetch(url, init),
  });
  await rejectsWith(garbledRole(), "invalid_params", /no usable IAM role/);
  const roleListDown = credentialChain({
    ...inputs(),
    fetch: (url, init) =>
      url.endsWith("/security-credentials/")
        ? Promise.resolve(new Response("", { status: 503 }))
        : s3.fetch(url, init),
  });
  await rejectsWith(roleListDown(), "unavailable", /instance metadata: HTTP 503/);
  const badToken = credentialChain({
    ...inputs(),
    fetch: (url, init) =>
      url.endsWith("/api/token")
        ? Promise.resolve(new Response("", { status: 200 }))
        : s3.fetch(url, init),
  });
  await rejectsWith(badToken(), "unavailable", /unusable session token/);
  const refused = credentialChain({
    ...inputs(),
    fetch: () => Promise.resolve(new Response("", { status: 500 })),
  });
  await rejectsWith(refused(), "unavailable", /HTTP 500/);
  const brokenBody = credentialChain({
    ...inputs(),
    fetch: (url, init) =>
      url.endsWith("/security-credentials/")
        ? Promise.resolve(
            new Response(
              new ReadableStream({
                pull(controller) {
                  controller.error(new Error("connection reset"));
                },
              }),
              { status: 200 },
            ),
          )
        : s3.fetch(url, init),
  });
  await rejectsWith(brokenBody(), "unavailable", /broke off \(connection reset\)/);
  throwsWith(
    () => credentialChain(inputs({ hostEnv: { AWS_EC2_METADATA_DISABLED: "TRUE" } })),
    "invalid_params",
    /no AWS credentials/,
  );
});

test("ECS container credentials use the relative URI and token", async () => {
  s3.ecsToken = "ecs-token";
  const chain = credentialChain(
    inputs({
      hostEnv: {
        AWS_CONTAINER_CREDENTIALS_RELATIVE_URI: "/v2/credentials/abc",
        AWS_CONTAINER_AUTHORIZATION_TOKEN: "ecs-token",
      },
    }),
  );
  assert.equal((await chain()).sessionToken, "instance-token");
  assert.equal(s3.seen[0]?.url.toString(), "http://169.254.170.2/v2/credentials/abc");
  assert.equal(s3.seen[0]?.headers["authorization"], "ecs-token");
  const wrong = credentialChain(
    inputs({ hostEnv: { AWS_CONTAINER_CREDENTIALS_RELATIVE_URI: "/v2/credentials/abc" } }),
  );
  await rejectsWith(wrong(), "unavailable", /HTTP 403/);
  throwsWith(
    () =>
      credentialChain(
        inputs({
          hostEnv: {
            AWS_CONTAINER_CREDENTIALS_RELATIVE_URI: "/x",
            AWS_CONTAINER_AUTHORIZATION_TOKEN: "bad\ntoken",
          },
        }),
      ),
    "invalid_params",
    /AUTHORIZATION_TOKEN/,
  );
});

test("container URIs stay on the endpoint the grant covers", () => {
  assert.equal(containerCredentialsUrl({}), null);
  assert.equal(
    containerCredentialsUrl({ AWS_CONTAINER_CREDENTIALS_FULL_URI: "http://169.254.170.2/creds" }),
    "http://169.254.170.2/creds",
  );
  for (const [name, value, match] of [
    ["AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", "creds", /must be a path/],
    ["AWS_CONTAINER_CREDENTIALS_RELATIVE_URI", "//evil.example/x", /must be a path/],
    ["AWS_CONTAINER_CREDENTIALS_FULL_URI", "not a url", /not a URL/],
    ["AWS_CONTAINER_CREDENTIALS_FULL_URI", "http://evil.example/creds", /must be on/],
    ["AWS_CONTAINER_CREDENTIALS_FULL_URI", "http://u:p@169.254.170.2/creds", /must be on/],
  ] as const) {
    throwsWith(() => containerCredentialsUrl({ [name]: value }), "invalid_params", match);
  }
});
