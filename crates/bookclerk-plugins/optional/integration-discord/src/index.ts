/**
 * Discord integration (workerd guest).
 *
 * Connects this library to the hosted bot in `tools/discord`. The work
 * happens in `guest.ts`; this module hands it the bindings.
 */

import {
  BookclerkEntrypoint,
  RemoteLibraryEntrypoint,
  type EventBatch,
  type HealthOk,
  type HostWebSocket,
  type PluginDescribe,
  type PluginMigration,
  type QueueBatch,
  type SocketMessageData,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";
import * as guest from "./guest.ts";
import { readSettings } from "./settings.ts";
import { migrationsFor } from "./store.ts";

/**
 * Seconds before a code the bot did not get is sent again. The code is on
 * someone's screen now, so the first tries come fast.
 *
 * @param attempts - How often it was delivered, at least once.
 * @returns 5 seconds, doubled each time up to a minute.
 */
export function codeDelay(attempts: number): number {
  return Math.min(60, 5 * 2 ** Math.min(attempts - 1, 4));
}

/** What the isolate keeps between calls. */
const STATE: guest.GuestState = { opening: undefined };

/**
 * The call context for an entrypoint's bindings.
 *
 * @param env - The entrypoint's `env`.
 * @returns Settings, clock and bindings.
 */
export function contextOf(env: Env): guest.Context {
  return {
    settings: readSettings(env.CONFIG),
    fetch: (url, init) => fetch(url, init),
    db: env.DISCORD_STATE,
    sockets: env.SOCKETS,
    patrons: env.PATRONS,
    library: env.LIBRARY,
    discover: env.DISCOVER,
    // The plugin requests only write access. The host enforces it on every add.
    addWish:
      env.EVENTS?.granted("activity.wishlist:write") === false
        ? undefined
        : env.ACTIVITY?.wishlist?.add,
    now: Date.now,
  };
}

/** `remoteLibrary` entrypoint: health and the first connection. */
export class RemoteLibrary extends RemoteLibraryEntrypoint<Env> {
  /**
   * Whether the bot can reach the library.
   *
   * @returns Not ok while there is no connection.
   */
  override health(): Promise<HealthOk> {
    return guest.health(contextOf(this.env));
  }

  /**
   * Connects to the bot. A bot that cannot be reached is tried again later.
   *
   * @returns Resolves when that was tried.
   */
  override start(): Promise<void> {
    return guest.start(STATE, contextOf(this.env));
  }
}

/** Default entrypoint: identity, events, codes, the schedule and the socket. */
export default class DiscordPlugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin.
   *
   * @returns Its display name.
   */
  override describe(): Promise<PluginDescribe> {
    return Promise.resolve({ displayName: "Discord" });
  }

  /**
   * Notes acquired books for the next post.
   *
   * @param batch - Delivered `book_acquired` events.
   */
  override async event(batch: EventBatch): Promise<void> {
    for (const message of batch.messages) {
      await guest.onAcquired(contextOf(this.env), message.json());
      message.ack();
    }
  }

  /**
   * Tells the bot about link codes someone just made.
   *
   * @param batch - Delivered `LinkCodeMade` messages.
   */
  override async queue(batch: QueueBatch): Promise<void> {
    for (const message of batch.messages) {
      try {
        await guest.onCode(STATE, contextOf(this.env), message.json());
        message.ack();
      } catch {
        message.retry({
          delaySeconds: codeDelay(message.attempts),
          reason: "the bot was not reached",
        });
      }
    }
  }

  /** Posts new books, and connects again if needed. */
  override async scheduled(): Promise<void> {
    await guest.onSchedule(STATE, contextOf(this.env));
  }

  /**
   * Handles a message from the bot.
   *
   * @param ws - The socket.
   * @param message - The message.
   */
  override async webSocketMessage(ws: HostWebSocket, message: SocketMessageData): Promise<void> {
    await guest.onMessage(contextOf(this.env), ws, message);
  }

  /**
   * Opens the connection again after it closed.
   *
   * @param _ws - The socket.
   * @param code - The close code.
   */
  override async webSocketClose(_ws: HostWebSocket, code: number): Promise<void> {
    await guest.onClose(STATE, contextOf(this.env), code);
  }

  /**
   * The migrations of `DISCORD_STATE`.
   *
   * @param binding - Binding name from `plugin.toml`.
   * @returns Its migrations, oldest first.
   */
  override databaseMigrations(binding: string): PluginMigration[] {
    return migrationsFor(binding);
  }
}
