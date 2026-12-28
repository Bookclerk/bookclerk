/**
 * Cloudflare R2 destination (workerd guest).
 *
 * Exports the `storage` entrypoint `plugin.toml` declares, served by the
 * SDK's `ObjectStoreDestination` over the bucket's S3 API (`@bookclerk/bucket-store`),
 * with the change feed read from the bucket's notification queue; the
 * guided setup as the `provisioning` entrypoint; and the `stream_copy` job
 * on the default entrypoint. This module only wires them up.
 */

import {
  BookclerkEntrypoint,
  ObjectStoreDestination,
  ProvisioningEntrypoint,
  StorageEntrypoint,
  streamCopy,
  type ByteRange,
  type ChangesPage,
  type ChangesRequest,
  type CopyResult,
  type DeprovisionRequest,
  type JobCompletion,
  type JobController,
  type ListOptions,
  type ListPage,
  type ObjectMetadata,
  type PluginDescribe,
  type Provisioned,
  type ProvisionRequest,
  type PutResult,
  type ReadResult,
  type WriteOptions,
} from "@bookclerk/plugin-sdk/workerd";
import type { Env } from "../bookclerk-configuration.js";

import { RPC_FEATURES, destinationFrom, provisioningFrom } from "./destination.ts";

/** `storage` entrypoint: one line per storage method. */
export class Storage extends StorageEntrypoint<Env> {
  /** The destination, built on first use. */
  #built: ObjectStoreDestination | null = null;

  /**
   * The destination for this instance.
   *
   * @returns The destination.
   */
  get #dest(): ObjectStoreDestination {
    this.#built ??= destinationFrom(this.env);
    return this.#built;
  }

  /** @inheritDoc */
  override head(key: string): Promise<ObjectMetadata | null> {
    return this.#dest.head(key);
  }
  /** @inheritDoc */
  override list(options: ListOptions): Promise<ListPage> {
    return this.#dest.list(options);
  }
  /** @inheritDoc */
  override get(key: string, options?: { range?: ByteRange }): Promise<ReadResult> {
    return this.#dest.get(key, options);
  }
  /** @inheritDoc */
  override put(
    key: string,
    body: ReadableStream<Uint8Array>,
    options?: WriteOptions,
  ): Promise<PutResult> {
    return this.#dest.put(key, body, options);
  }
  /** @inheritDoc */
  override copy(from: string, to: string): Promise<CopyResult> {
    return this.#dest.copy(from, to);
  }
  /** @inheritDoc */
  override delete(key: string): Promise<void> {
    return this.#dest.delete(key);
  }
  /** @inheritDoc */
  override deleteIfMatch(key: string, etag: string): Promise<void> {
    return this.#dest.deleteIfMatch(key, etag);
  }
  /** @inheritDoc */
  override commit(key: string, commitToken: string): Promise<PutResult> {
    return this.#dest.commit(key, commitToken);
  }
  /** @inheritDoc */
  override abortStage(key: string, commitToken: string): Promise<void> {
    return this.#dest.abortStage(key, commitToken);
  }
  /** @inheritDoc */
  override changes(request: ChangesRequest): Promise<ChangesPage> {
    return this.#dest.changes(request);
  }
  /** @inheritDoc */
  override translateKeys(keys: string[]): Promise<string[]> {
    return this.#dest.translateKeys(keys);
  }
}

/** `provisioning` entrypoint: the guided setup. */
export class Provisioning extends ProvisioningEntrypoint<Env> {
  /** @inheritDoc */
  override provision(request: ProvisionRequest): Promise<Provisioned> {
    return provisioningFrom(this.env).provision(request);
  }
  /** @inheritDoc */
  override deprovision(request: DeprovisionRequest): Promise<void> {
    return provisioningFrom(this.env).deprovision(request);
  }
}

/** Identity the host merges over `plugin.toml`, and the `stream_copy` job. */
export default class R2Plugin extends BookclerkEntrypoint<Env> {
  /**
   * Describes the plugin: what R2 does natively, so the host runs its own
   * fallback for the rest.
   *
   * @returns Display name and features.
   */
  override describe(): Promise<PluginDescribe> {
    return Promise.resolve({ displayName: "Cloudflare R2", rpcFeatures: RPC_FEATURES });
  }

  /**
   * Runs the `stream_copy` job: copies an object from the job's input into
   * this destination.
   *
   * @param controller - The job.
   * @returns The completion.
   */
  override job(controller: JobController): Promise<JobCompletion> {
    return streamCopy(controller);
  }
}
