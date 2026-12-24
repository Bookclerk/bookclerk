/**
 * A remote library that syncs positions and keeps no listening history
 * (test fixture): `listeningSessions` stays the SDK's default, which
 * answers `unsupported`.
 */
import { BookclerkEntrypoint, RemoteLibraryEntrypoint } from "@bookclerk/plugin-sdk/workerd";

/** `remoteLibrary` entrypoint with no positions to report. */
export class RemoteLibrary extends RemoteLibraryEntrypoint {
  /**
   * Reports no positions.
   *
   * @returns An empty list.
   */
  syncListening() {
    return Promise.resolve([]);
  }
}

/** Identity the host merges over `plugin.toml`. */
export default class HistoryPlugin extends BookclerkEntrypoint {
  /**
   * Describes the fixture.
   *
   * @returns Display name.
   */
  async describe() {
    return { displayName: "History probe" };
  }
}
