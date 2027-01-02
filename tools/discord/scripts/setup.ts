// Sets the Discord application up for the deployed Worker. The deploy
// workflow runs it twice:
//
//   node scripts/setup.ts check
//     Before the deploy: the three values belong to one application.
//   node scripts/setup.ts apply https://discord.<DOMAIN>
//     After the deploy: registers the slash commands, sets what the bot asks
//     for when it is added to a server, and points Discord at the Worker.
//
// Both can be repeated. Environment: DISCORD_BOT_ID, DISCORD_BOT_KEY and
// DISCORD_BOT_TOKEN. No message printed here repeats one of them, or
// Discord's reply.

import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { COMMANDS } from "../commands.ts";
import { API } from "../discord.ts";
import { SERVER_PERMISSIONS } from "../interactions.ts";
import { isObject } from "../library-key.ts";

/** What adding the bot to a server asks for. */
export const PERMISSIONS = String(SERVER_PERMISSIONS);

/** Largest reply read, in UTF-16 code units. */
export const MAX_REPLY = 256 * 1024;

/** The application's own values. */
export interface Credentials {
  /** Its id: 17 to 20 digits. */
  readonly id: string;
  /** Its public key: 64 lowercase hex digits. */
  readonly key: string;
  /** Its bot's token. */
  readonly token: string;
}

/** The parts of an application that identify it. */
export type Application = Omit<Credentials, "token">;

/** Sends a request; `fetch`, or a stand-in in tests. */
export type FetchFn = (url: string, init: RequestInit) => Promise<Response>;

/** An application id. */
const ID = /^[0-9]{17,20}$/;

/** A public key. */
const KEY = /^[0-9a-f]{64}$/;

/** A bot token, which goes into a header: printable ASCII without spaces. */
const TOKEN = /^[!-~]{50,200}$/;

/** A Worker address: an https origin on a lowercase host name. */
const ORIGIN = /^https:\/\/(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;

/**
 * Reads which application Discord says a token belongs to.
 *
 * @param text - Body of `GET /applications/@me`.
 * @returns The application, or undefined when the reply is not one.
 */
export function parseApplication(text: string): Application | undefined {
  if (text.length > MAX_REPLY) return undefined;
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!isObject(json)) return undefined;
  const { id, verify_key: key } = json;
  if (typeof id !== "string" || !ID.test(id)) return undefined;
  if (typeof key !== "string" || !KEY.test(key)) return undefined;
  return { id, key };
}

/** The website, which the application's description links to. */
const SITE = "https://bookclerk.app";

/** Keep the first paragraph short enough for the profile popover. */
export const BIO = [
  "Find books and podcasts, get recommendations and pick your club’s next read.",
  "Try /recommend with a title, author or mood. Use /book for details, /series for reading order and /podcasts to browse episodes.",
  "Link your Bookclerk library for private price checks, taste matches and a wishlist. Start with /help.",
  SITE,
].join("\n\n");

/** Replace only Bookclerk's earlier default descriptions. Preserve custom bios. */
const PREVIOUS = new Set([
  "Search your Bookclerk library, get recommendations and hear about new books in Discord.",
  "Your Bookclerk audiobook library in Discord, and a book club for your server.",
]);

/**
 * Whether a text has an address of the website in it.
 *
 * @param text - The text.
 * @returns True for the website's own host, not for one that starts like it.
 */
function namesSite(text: string): boolean {
  const { host } = new URL(SITE);
  return (text.match(/https:\/\/[^\s)>\]]+/g) ?? []).some(
    (address) => URL.canParse(address) && new URL(address).hostname.replace(/\.$/, "") === host,
  );
}

/** Longest description that is changed, in UTF-16 code units. */
const MAX_DESCRIPTION = 400;

/**
 * Update a stock description or append the website to a custom profile.
 *
 * @param text - Body of `GET /applications/@me`, which
 *   {@link parseApplication} accepted.
 * @returns The new description, or undefined when it needs no change or has
 *   no room for the link.
 */
export function describe(text: string): string | undefined {
  const json: unknown = JSON.parse(text);
  const had = isObject(json) && typeof json["description"] === "string" ? json["description"] : "";
  const plain = had
    .trim()
    .replace(/\s+https:\/\/bookclerk\.app\/?$/i, "")
    .trimEnd();
  if (had.trim() === "" || PREVIOUS.has(plain)) return BIO;
  if (namesSite(had)) return undefined;
  const linked = `${had.trimEnd()}\n\n${SITE}`;
  return linked.length > MAX_DESCRIPTION ? undefined : linked;
}

/**
 * Reads the three values from the environment.
 *
 * @param env - The environment.
 * @returns The values.
 * @throws {Error} When one is missing or malformed. The message names the
 *   variable, never its value.
 */
export function readCredentials(env: Readonly<Record<string, string | undefined>>): Credentials {
  const read = (name: string, shape: RegExp): string => {
    const value = env[name];
    if (value === undefined || value === "") throw new Error(`${name} is not set`);
    if (!shape.test(value)) throw new Error(`${name} does not look like one`);
    return value;
  };
  return {
    id: read("DISCORD_BOT_ID", ID),
    key: read("DISCORD_BOT_KEY", KEY),
    token: read("DISCORD_BOT_TOKEN", TOKEN),
  };
}

/**
 * Calls Discord as the bot.
 *
 * @param token - The bot token.
 * @param fetchFn - Sends the request.
 * @param method - HTTP method.
 * @param path - Path under {@link API}.
 * @param body - JSON body, for a call that has one.
 * @returns The reply's text.
 * @throws {Error} When Discord refuses or cannot be reached. The message
 *   holds the method, the kind of call and the status alone.
 */
async function call(
  token: string,
  fetchFn: FetchFn,
  method: "GET" | "PATCH" | "PUT",
  path: string,
  body?: unknown,
): Promise<string> {
  const target =
    path === "/users/@me"
      ? "the bot profile"
      : path.endsWith("/commands")
        ? "the slash commands"
        : "the application";
  const what = `${method} ${target}`;
  let status: number;
  let text: string;
  try {
    const response = await fetchFn(API + path, {
      method,
      headers: {
        Authorization: `Bot ${token}`,
        "Content-Type": "application/json",
        "User-Agent": "DiscordBot (https://bookclerk.app, 1)",
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      redirect: "manual",
      signal: AbortSignal.timeout(30_000),
    });
    status = response.status;
    text = await response.text();
  } catch {
    throw new Error(`${what}: Discord could not be reached`);
  }
  if (status !== 200) throw new Error(`${what}: Discord answered ${status}`);
  return text;
}

/**
 * Checks that the token, id and public key are one application's, so a
 * mixed-up secret stops the deploy before anything changes.
 *
 * @param credentials - The values.
 * @param fetchFn - Sends the request.
 * @returns Discord's reply about the application.
 * @throws {Error} When they are not, or Discord refuses the token.
 */
export async function check(credentials: Credentials, fetchFn: FetchFn): Promise<string> {
  const text = await call(credentials.token, fetchFn, "GET", "/applications/@me");
  const application = parseApplication(text);
  if (application === undefined) throw new Error("Discord's reply names no application");
  if (application.id !== credentials.id)
    throw new Error("DISCORD_BOT_ID is not the application DISCORD_BOT_TOKEN belongs to");
  if (application.key !== credentials.key)
    throw new Error("DISCORD_BOT_KEY is not the public key of DISCORD_BOT_TOKEN's application");
  return text;
}

/**
 * Accept a profile state only for the verified bot. Missing fields and
 * unexpected replies never authorize replacement of an existing banner.
 *
 * @param text - Discord's current user response.
 * @param id - Verified application ID.
 * @returns The current banner state, or undefined for an unrecognized reply.
 */
export function bannerState(text: string, id: string): "empty" | "present" | undefined {
  if (text.length > MAX_REPLY || !ID.test(id)) return;
  let user: unknown;
  try {
    user = JSON.parse(text);
  } catch {
    return;
  }
  if (!isObject(user) || user["id"] !== id || user["bot"] !== true) return;
  if (user["banner"] === null) return "empty";
  if (typeof user["banner"] === "string" && /^(?:a_)?[0-9a-f]{32}$/.test(user["banner"]))
    return "present";
  return;
}

/** Load the committed social card only when the verified bot has no banner. */
async function profileImage(): Promise<string> {
  const image = await readFile(resolve(import.meta.dirname, "../profile/banner.png"));
  return "data:image/png;base64," + image.toString("base64");
}

/**
 * Install the profile banner once, leaving the avatar and any existing banner alone.
 *
 * @param credentials - Checked bot identity.
 * @param fetchFn - Discord transport.
 * @param load - Read the deployment asset only on first setup.
 * @returns Whether a new banner was installed.
 */
export async function installBanner(
  { token, id }: Credentials,
  fetchFn: FetchFn,
  load = profileImage,
) {
  const path = "/users/@me";
  const state = bannerState(await call(token, fetchFn, "GET", path), id);
  if (state === "present") return false;
  if (state !== "empty") throw new Error("Discord did not confirm the bot's banner state");
  const updated = await call(token, fetchFn, "PATCH", path, { banner: await load() });
  if (bannerState(updated, id) !== "present")
    throw new Error("Discord did not confirm the new banner");
  return true;
}

/**
 * Sets how the bot can be added, links its description to the website,
 * registers the commands, which name those
 * ways, and points Discord at the Worker. Update the optional profile
 * after registration so it cannot interrupt command setup.
 *
 * @returns A non-sensitive deployment summary.
 *
 * @param credentials - The values.
 * @param origin - The Worker's address, `https://` and a host name.
 * @param fetchFn - Sends the requests.
 * @throws {Error} When the address is not one, or Discord refuses a call.
 */
export async function apply(
  credentials: Credentials,
  origin: string,
  fetchFn: FetchFn,
): Promise<string> {
  if (!ORIGIN.test(origin)) throw new Error("The Worker's address is not an https origin");
  const description = describe(await check(credentials, fetchFn));
  const { id, token } = credentials;
  await call(token, fetchFn, "PATCH", "/applications/@me", {
    ...(description === undefined ? {} : { description }),
    integration_types_config: {
      "0": {
        oauth2_install_params: {
          scopes: ["applications.commands", "bot"],
          permissions: PERMISSIONS,
        },
      },
      // For one person's own account, where there is nothing to permit.
      "1": { oauth2_install_params: { scopes: ["applications.commands"], permissions: "0" } },
    },
  });
  await call(token, fetchFn, "PUT", `/applications/${id}/commands`, COMMANDS);
  await call(token, fetchFn, "PATCH", "/applications/@me", {
    interactions_endpoint_url: `${origin}/v1/interactions`,
  });
  const installed = await installBanner(credentials, fetchFn);
  return (
    "Profile description " +
    (description === BIO ? "updated" : "preserved") +
    ", banner " +
    (installed ? "installed" : "preserved")
  );
}

/**
 * Runs one command of this script.
 *
 * @param args - The command line: `check`, or `apply` and an address.
 * @param env - The environment.
 * @param fetchFn - Sends the requests.
 * @returns What to print.
 * @throws {Error} When the command line is wrong or a step fails.
 */
export async function run(
  args: readonly string[],
  env: Readonly<Record<string, string | undefined>>,
  fetchFn: FetchFn,
): Promise<string> {
  const [command, origin] = args;
  if (command === "check" && args.length === 1) {
    await check(readCredentials(env), fetchFn);
    return "The Discord id, public key and token belong together";
  }
  if (command === "apply" && origin !== undefined && args.length === 2) {
    const profile = await apply(readCredentials(env), origin, fetchFn);
    return `Registered ${COMMANDS.length} commands. Discord now calls ${origin}. ${profile}.`;
  }
  throw new Error("usage: setup.ts check | setup.ts apply https://<host>");
}

/**
 * Runs the script and prints its outcome.
 *
 * @param args - The command line, as {@link run} takes it.
 * @param env - The environment.
 * @param fetchFn - Sends the requests.
 * @param output - Where to print.
 * @returns The exit code: 0, or 1 when a step failed.
 */
export async function main(
  args: readonly string[],
  env: Readonly<Record<string, string | undefined>>,
  fetchFn: FetchFn,
  output: Pick<Console, "log" | "error">,
): Promise<number> {
  try {
    output.log(await run(args, env, fetchFn));
    return 0;
  } catch (error) {
    output.error(error instanceof Error ? error.message : "setup failed");
    return 1;
  }
}

// import.meta.main needs Node 24.2; the tool supports Node 22.18. Inside the
// Workers test runtime there is no file name, and nothing runs.
if (import.meta.filename !== undefined && process.argv[1] === import.meta.filename)
  process.exitCode = await main(process.argv.slice(2), process.env, fetch, console);
