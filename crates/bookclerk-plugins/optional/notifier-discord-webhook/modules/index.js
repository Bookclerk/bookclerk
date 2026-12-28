/**
 * Discord webhook notifier (workerd guest).
 *
 * Exports the `notifier` entrypoint `plugin.toml` declares. Each send is one
 * POST to the channel's webhook, laid out by `discord.ts`. This module only
 * makes the call and adapts typed failures to `PluginError`. Nothing here
 * logs: the webhook link holds a token.
 */
import { BookclerkEntrypoint, NotifierEntrypoint, PluginError, } from "@bookclerk/plugin-sdk/workerd";
import { DiscordFailure, MAX_REPLY_BYTES, SEND_TIMEOUT_MS, parseAddress, parseWebhookUrl, readReply, webhookBody, } from "./discord.js";
import { VERSION } from "./version.js";
/**
 * Reads a response body as text, up to `MAX_REPLY_BYTES`.
 *
 * @param response - Discord's answer.
 * @returns The text; empty when the body is missing, too long or cut off,
 *   since the status alone says whether the message was stored.
 */
async function readBody(response) {
    if (response.body === null)
        return "";
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let text = "";
    let size = 0;
    try {
        for (;;) {
            const { done, value } = await reader.read();
            if (done)
                return text + decoder.decode();
            size += value.byteLength;
            if (size > MAX_REPLY_BYTES) {
                await reader.cancel();
                return "";
            }
            text += decoder.decode(value, { stream: true });
        }
    }
    catch {
        return "";
    }
}
/**
 * Runs `call`, turning a `DiscordFailure` into the `PluginError` the host
 * reads.
 *
 * @param call - The work.
 * @returns Its result.
 * @throws {PluginError} For a `DiscordFailure`; other errors pass through.
 */
async function guarded(call) {
    try {
        return await call();
    }
    catch (err) {
        if (!(err instanceof DiscordFailure))
            throw err;
        throw new PluginError(err.code, err.message, err.retryAfterMs === undefined ? undefined : { retryAfterMs: err.retryAfterMs });
    }
}
/** `notifier` entrypoint: one post per message, in the library's channel or a patron's own. */
export class Notifier extends NotifierEntrypoint {
    /**
     * The channel's webhook, from this instance's settings.
     *
     * @returns The URL to post to.
     * @throws {DiscordFailure} When the link is missing or malformed.
     */
    webhook() {
        return parseWebhookUrl(this.env.SECRETS["webhook_url"]);
    }
    /**
     * Checks the channel's link without a request, so a probe never posts. An
     * instance with no link serves only patrons' own webhooks.
     *
     * @returns Ready unless the link is one Discord does not give out.
     */
    health() {
        try {
            if ((this.env.SECRETS["webhook_url"] ?? "").trim() !== "")
                this.webhook();
            return Promise.resolve({ ok: true, detail: "" });
        }
        catch (err) {
            if (err instanceof DiscordFailure)
                return Promise.resolve({ ok: false, detail: err.message });
            throw err;
        }
    }
    /**
     * Posts one message.
     *
     * @param params - The rendered message and its destination.
     * @returns The id Discord gave the message, and the channel or thread it
     *   is in.
     * @throws {PluginError} When the message was not posted.
     */
    send(params) {
        return guarded(() => this.post(params));
    }
    /**
     * Checks a patron's own webhook link, without a request.
     *
     * @param params - The address document the patron entered.
     * @returns The address to store and the label shown for it.
     * @throws {PluginError} `invalid_params` when it is not a webhook link.
     */
    validateDestination(params) {
        return guarded(async () => {
            const { addressJson, label } = parseAddress(params.addressJson);
            return { addressJson, label };
        });
    }
    /**
     * Makes the request of one send.
     *
     * @param params - The rendered message and its destination.
     * @returns What Discord said about the stored message.
     * @throws {DiscordFailure} When the message was not posted.
     */
    async post({ message, destination }) {
        const url = destination.kind === "personal" ? parseAddress(destination.addressJson).url : this.webhook();
        const body = JSON.stringify(webhookBody(message));
        let response;
        try {
            response = await fetch(url, {
                method: "POST",
                headers: {
                    "content-type": "application/json",
                    "user-agent": `Bookclerk-Discord-Webhook/${VERSION}`,
                },
                body,
                redirect: "manual",
                signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
            });
        }
        catch {
            throw new DiscordFailure("unavailable", "Discord could not be reached");
        }
        return readReply({
            status: response.status,
            retryAfter: response.headers.get("retry-after"),
            body: await readBody(response),
        });
    }
}
/** Identity the host merges over `plugin.toml`. */
export default class DiscordWebhookPlugin extends BookclerkEntrypoint {
    /**
     * Describes the plugin.
     *
     * @returns Display name.
     */
    async describe() {
        return { displayName: "Discord webhook" };
    }
}
