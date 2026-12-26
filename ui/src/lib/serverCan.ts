/**
 * What this server can do with books at all, whoever asks: a library with
 * no storage lists books and tells about them, but has nowhere to download
 * one to and nothing to play. The app then leaves those buttons out rather
 * than offer what always fails.
 *
 * This is about the server. What the patron may do is on the session
 * (`can_acquire`) and in {@link "lib/desktop".canListenAs}.
 *
 * @module
 */
import { createContext, useContext } from "react";
import type { AuthSession } from "@/lib/api";

/** What the server can do with books. */
export interface ServerCan {
  /** The library has a storage destination to download books to. */
  acquire: boolean;
  /** This server has one, so books can play from it. */
  play: boolean;
}

/** A server that can do both, which most can. */
export const SERVER_CAN_ALL: ServerCan = { acquire: true, play: true };

/** A server with no storage. */
export const SERVER_CAN_NEITHER: ServerCan = { acquire: false, play: false };

/** What the server the app talks to can do, as its session check reported. */
export const ServerCanContext = createContext<ServerCan>(SERVER_CAN_ALL);

/**
 * Reads what the server can do.
 *
 * @returns What the nearest {@link ServerCanContext} holds.
 */
export function useServerCan(): ServerCan {
  return useContext(ServerCanContext);
}

/**
 * What a session says of its server.
 *
 * @param session - The session check's answer.
 * @returns What the server can do; everything when it did not say, as a
 *   server from before it could be asked.
 */
export function serverCanOf(
  session: Pick<AuthSession, "acquires_books" | "plays_books">,
): ServerCan {
  return { acquire: session.acquires_books !== false, play: session.plays_books !== false };
}
