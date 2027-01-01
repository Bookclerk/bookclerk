/**
 * GENERATED FILE - do not edit. Run `python3 scripts/gen-plugin-abi.py --write` after changing crates/bookclerk-plugin-abi/schema/plugin.capnp.
 *
 * Unpacked single-segment Cap'n Proto codecs for every struct and method
 * envelope in `plugin.capnp`. Layout numbers come from
 * `schema/plugin.layout.json` (Cap'n Proto compiler output), not from
 * hand-derived tables. Pointer targets are allocated in declaration order,
 * depth first, which matches the `capnpc-rust` builder so Rust, TypeScript,
 * and Python produce byte-identical messages for the same value.
 *
 * @internal
 * @module
 */

import * as A from "./abi.js";
import type * as T from "./generated.js";
import {
  CapnpMessage,
  CapnpReader,
  NO_CAPS,
  type CapTable,
  type CapnpStruct,
  type StructReader,
} from "./db-capnp.js";

/**
 * Struct codec over the runtime Cap'n builders/readers.
 *
 * @internal
 */
export interface StructCodec<V> {
  /** Data section size in 64-bit words. */
  readonly dataWords: number;
  /** Pointer section size in pointers. */
  readonly pointerCount: number;
  /** Writes `value` into an allocated struct of this codec's size. */
  write(s: CapnpStruct, value: V, caps: CapTable): void;
  /** Reads a value from a struct at least this codec's size. */
  read(s: StructReader, caps: CapTable): V;
}

/**
 * Encodes `value` as a standalone unpacked Cap'n message.
 *
 * @param codec - Root struct codec.
 * @param value - Value to encode.
 * @param caps - Transport capability table (required only for interface-typed fields).
 * @returns Unpacked Cap'n stream bytes.
 * @internal
 */
export function encodeMessage<V>(codec: StructCodec<V>, value: V, caps: CapTable = NO_CAPS): Uint8Array {
  const msg = new CapnpMessage();
  codec.write(msg.initRoot(codec.dataWords, codec.pointerCount), value, caps);
  return msg.finish();
}

/**
 * Decodes a standalone unpacked Cap'n message.
 *
 * @param codec - Root struct codec.
 * @param bytes - Unpacked Cap'n stream.
 * @param caps - Transport capability table (required only for interface-typed fields).
 * @returns Decoded value.
 * @internal
 */
export function decodeMessage<V>(codec: StructCodec<V>, bytes: Uint8Array, caps: CapTable = NO_CAPS): V {
  return codec.read(new CapnpReader(bytes).root(codec.dataWords, codec.pointerCount), caps);
}

function ord(table: readonly string[], name: string, enumName: string): number {
  const i = table.indexOf(name);
  if (i < 0) {
    throw new Error(`unknown ${enumName} value: ${name}`);
  }
  return i;
}

function fromOrd<S extends string>(table: readonly S[], ordinal: number, enumName: string): S {
  const v = table[ordinal];
  if (v === undefined) {
    throw new Error(`unknown ${enumName} ordinal: ${ordinal}`);
  }
  return v;
}

// An open enum: an ordinal newer than this SDK reads as `fallback`.
function fromOrdOr<S extends string>(table: readonly S[], ordinal: number, fallback: S): S {
  return table[ordinal] ?? fallback;
}

function unknownUnion(struct: string, member: string | number): Error {
  return new Error(`unknown ${struct} union member: ${String(member)}`);
}

/** Default for absent `Data` fields (Cap'n Proto empty blob). */
const EMPTY_BYTES = new Uint8Array(0);

/**
 * Params envelope of `ByteSource.pull`.
 *
 * @internal
 */
export interface ByteSourcePullParams {
  maxBytes: number;
}

/**
 * Results envelope of `ByteSource.pull`.
 *
 * @internal
 */
export interface ByteSourcePullResults {
  result: T.PullReply;
}

/**
 * Params envelope of `Destination.head`.
 *
 * @internal
 */
export interface DestinationHeadParams {
  key: string;
}

/**
 * Results envelope of `Destination.head`.
 *
 * @internal
 */
export interface DestinationHeadResults {
  result: T.HeadReply;
}

/**
 * Params envelope of `Destination.list`.
 *
 * @internal
 */
export interface DestinationListParams {
  options: T.ListOptions;
}

/**
 * Results envelope of `Destination.list`.
 *
 * @internal
 */
export interface DestinationListResults {
  result: T.ListReply;
}

/**
 * Params envelope of `Destination.get`.
 *
 * @internal
 */
export interface DestinationGetParams {
  key: string;
  options: T.ReadOptions;
}

/**
 * Results envelope of `Destination.get`.
 *
 * @internal
 */
export interface DestinationGetResults {
  result: T.GetReply;
}

/**
 * Params envelope of `Destination.put`.
 *
 * @internal
 */
export interface DestinationPutParams {
  key: string;
  body?: T.ByteSource | null;
  options: T.WriteOptions;
}

/**
 * Results envelope of `Destination.put`.
 *
 * @internal
 */
export interface DestinationPutResults {
  result: T.PutReply;
}

/**
 * Params envelope of `Destination.copy`.
 *
 * @internal
 */
export interface DestinationCopyParams {
  from: string;
  to: string;
}

/**
 * Results envelope of `Destination.copy`.
 *
 * @internal
 */
export interface DestinationCopyResults {
  result: T.CopyReply;
}

/**
 * Params envelope of `Destination.delete`.
 *
 * @internal
 */
export interface DestinationDeleteParams {
  key: string;
}

/**
 * Results envelope of `Destination.delete`.
 *
 * @internal
 */
export interface DestinationDeleteResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Destination.commit`.
 *
 * @internal
 */
export interface DestinationCommitParams {
  key: string;
  commitToken: string;
}

/**
 * Results envelope of `Destination.commit`.
 *
 * @internal
 */
export interface DestinationCommitResults {
  result: T.PutReply;
}

/**
 * Params envelope of `Destination.abortStage`.
 *
 * @internal
 */
export interface DestinationAbortStageParams {
  key: string;
  commitToken: string;
}

/**
 * Results envelope of `Destination.abortStage`.
 *
 * @internal
 */
export interface DestinationAbortStageResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Destination.move`.
 *
 * @internal
 */
export interface DestinationMoveParams {
  from: string;
  to: string;
  options: T.MoveOptions;
}

/**
 * Results envelope of `Destination.move`.
 *
 * @internal
 */
export interface DestinationMoveResults {
  result: T.MoveReply;
}

/**
 * Params envelope of `Destination.moveMany`.
 *
 * @internal
 */
export interface DestinationMoveManyParams {
  request: T.MoveManyRequest;
}

/**
 * Results envelope of `Destination.moveMany`.
 *
 * @internal
 */
export interface DestinationMoveManyResults {
  result: T.MoveManyReply;
}

/**
 * Params envelope of `Destination.deleteMany`.
 *
 * @internal
 */
export interface DestinationDeleteManyParams {
  keys: string[];
}

/**
 * Results envelope of `Destination.deleteMany`.
 *
 * @internal
 */
export interface DestinationDeleteManyResults {
  result: T.DeleteManyReply;
}

/**
 * Params envelope of `Destination.headMany`.
 *
 * @internal
 */
export interface DestinationHeadManyParams {
  keys: string[];
}

/**
 * Results envelope of `Destination.headMany`.
 *
 * @internal
 */
export interface DestinationHeadManyResults {
  result: T.HeadManyReply;
}

/**
 * Params envelope of `Destination.changes`.
 *
 * @internal
 */
export interface DestinationChangesParams {
  request: T.ChangesRequest;
}

/**
 * Results envelope of `Destination.changes`.
 *
 * @internal
 */
export interface DestinationChangesResults {
  result: T.ChangesReply;
}

/**
 * Params envelope of `Destination.translateKeys`.
 *
 * @internal
 */
export interface DestinationTranslateKeysParams {
  keys: string[];
}

/**
 * Results envelope of `Destination.translateKeys`.
 *
 * @internal
 */
export interface DestinationTranslateKeysResults {
  result: T.TranslateKeysReply;
}

/**
 * Params envelope of `Destination.deleteIfMatch`.
 *
 * @internal
 */
export interface DestinationDeleteIfMatchParams {
  key: string;
  etag: string;
}

/**
 * Results envelope of `Destination.deleteIfMatch`.
 *
 * @internal
 */
export interface DestinationDeleteIfMatchResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Source.open`.
 *
 * @internal
 */
export interface SourceOpenParams {
  key: string;
}

/**
 * Results envelope of `Source.open`.
 *
 * @internal
 */
export interface SourceOpenResults {
  result: T.OpenReply;
}

/**
 * Params envelope of `ProgressSink.report`.
 *
 * @internal
 */
export interface ProgressSinkReportParams {
  percent: number;
  message: string;
}

/**
 * Results envelope of `ProgressSink.report`.
 *
 * @internal
 */
export interface ProgressSinkReportResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Cancellation.poll`.
 *
 * @internal
 */
export interface CancellationPollParams {
}

/**
 * Results envelope of `Cancellation.poll`.
 *
 * @internal
 */
export interface CancellationPollResults {
  cancelled: boolean;
}

/**
 * Params envelope of `JobRunner.job`.
 *
 * @internal
 */
export interface JobRunnerJobParams {
  controller: T.JobController;
}

/**
 * Results envelope of `JobRunner.job`.
 *
 * @internal
 */
export interface JobRunnerJobResults {
  result: T.HandleReply;
}

/**
 * Params envelope of `EventConsumer.event`.
 *
 * @internal
 */
export interface EventConsumerEventParams {
  batch: T.EventBatch;
}

/**
 * Results envelope of `EventConsumer.event`.
 *
 * @internal
 */
export interface EventConsumerEventResults {
  result: T.EventBatchReply;
}

/**
 * Params envelope of `EventPublisher.publish`.
 *
 * @internal
 */
export interface EventPublisherPublishParams {
  event: T.PluginEvent;
}

/**
 * Results envelope of `EventPublisher.publish`.
 *
 * @internal
 */
export interface EventPublisherPublishResults {
  result: T.PublishReply;
}

/**
 * Params envelope of `EventPublisher.read`.
 *
 * @internal
 */
export interface EventPublisherReadParams {
  request: T.EventReadRequest;
}

/**
 * Results envelope of `EventPublisher.read`.
 *
 * @internal
 */
export interface EventPublisherReadResults {
  result: T.EventReadReply;
}

/**
 * Params envelope of `ScheduledHandler.scheduled`.
 *
 * @internal
 */
export interface ScheduledHandlerScheduledParams {
  controller: T.ScheduledController;
  cancel?: T.Cancellation | null;
}

/**
 * Results envelope of `ScheduledHandler.scheduled`.
 *
 * @internal
 */
export interface ScheduledHandlerScheduledResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `QueueConsumer.queue`.
 *
 * @internal
 */
export interface QueueConsumerQueueParams {
  batch: T.QueueBatch;
}

/**
 * Results envelope of `QueueConsumer.queue`.
 *
 * @internal
 */
export interface QueueConsumerQueueResults {
  result: T.QueueBatchReply;
}

/**
 * Params envelope of `QueueProducer.send`.
 *
 * @internal
 */
export interface QueueProducerSendParams {
  message: T.QueueSendMessage;
}

/**
 * Results envelope of `QueueProducer.send`.
 *
 * @internal
 */
export interface QueueProducerSendResults {
  result: T.QueueSendReply;
}

/**
 * Params envelope of `QueueProducer.sendBatch`.
 *
 * @internal
 */
export interface QueueProducerSendBatchParams {
  messages: T.QueueSendMessage[];
  delaySeconds: number;
}

/**
 * Results envelope of `QueueProducer.sendBatch`.
 *
 * @internal
 */
export interface QueueProducerSendBatchResults {
  result: T.QueueSendReply;
}

/**
 * Params envelope of `KvNamespace.get`.
 *
 * @internal
 */
export interface KvNamespaceGetParams {
  key: string;
}

/**
 * Results envelope of `KvNamespace.get`.
 *
 * @internal
 */
export interface KvNamespaceGetResults {
  result: T.KvGetReply;
}

/**
 * Params envelope of `KvNamespace.put`.
 *
 * @internal
 */
export interface KvNamespacePutParams {
  key: string;
  value: Uint8Array;
  options: T.KvPutOptions;
}

/**
 * Results envelope of `KvNamespace.put`.
 *
 * @internal
 */
export interface KvNamespacePutResults {
  result: T.KvPutReply;
}

/**
 * Params envelope of `KvNamespace.delete`.
 *
 * @internal
 */
export interface KvNamespaceDeleteParams {
  key: string;
}

/**
 * Results envelope of `KvNamespace.delete`.
 *
 * @internal
 */
export interface KvNamespaceDeleteResults {
  result: T.KvDeleteReply;
}

/**
 * Params envelope of `KvNamespace.list`.
 *
 * @internal
 */
export interface KvNamespaceListParams {
  options: T.KvListOptions;
}

/**
 * Results envelope of `KvNamespace.list`.
 *
 * @internal
 */
export interface KvNamespaceListResults {
  result: T.KvListReply;
}

/**
 * Params envelope of `MetricsDataset.writeDataPoints`.
 *
 * @internal
 */
export interface MetricsDatasetWriteDataPointsParams {
  points: T.DataPoint[];
}

/**
 * Results envelope of `MetricsDataset.writeDataPoints`.
 *
 * @internal
 */
export interface MetricsDatasetWriteDataPointsResults {
  result: T.WriteDataPointsReply;
}

/**
 * Params envelope of `Sockets.connect`.
 *
 * @internal
 */
export interface SocketsConnectParams {
  request: T.SocketConnectRequest;
}

/**
 * Results envelope of `Sockets.connect`.
 *
 * @internal
 */
export interface SocketsConnectResults {
  result: T.SocketConnectReply;
}

/**
 * Params envelope of `Sockets.send`.
 *
 * @internal
 */
export interface SocketsSendParams {
  socket: string;
  frame: T.SocketFrame;
}

/**
 * Results envelope of `Sockets.send`.
 *
 * @internal
 */
export interface SocketsSendResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Sockets.close`.
 *
 * @internal
 */
export interface SocketsCloseParams {
  socket: string;
  code: number;
  reason: string;
}

/**
 * Results envelope of `Sockets.close`.
 *
 * @internal
 */
export interface SocketsCloseResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Sockets.setAttachment`.
 *
 * @internal
 */
export interface SocketsSetAttachmentParams {
  socket: string;
  attachment: Uint8Array;
}

/**
 * Results envelope of `Sockets.setAttachment`.
 *
 * @internal
 */
export interface SocketsSetAttachmentResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Sockets.list`.
 *
 * @internal
 */
export interface SocketsListParams {
}

/**
 * Results envelope of `Sockets.list`.
 *
 * @internal
 */
export interface SocketsListResults {
  result: T.SocketListReply;
}

/**
 * Params envelope of `Sockets.setHeartbeat`.
 *
 * @internal
 */
export interface SocketsSetHeartbeatParams {
  socket: string;
  heartbeat: T.SocketHeartbeat;
}

/**
 * Results envelope of `Sockets.setHeartbeat`.
 *
 * @internal
 */
export interface SocketsSetHeartbeatResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `SocketHandler.message`.
 *
 * @internal
 */
export interface SocketHandlerMessageParams {
  event: T.SocketMessage;
}

/**
 * Results envelope of `SocketHandler.message`.
 *
 * @internal
 */
export interface SocketHandlerMessageResults {
  result: T.SocketMessageReply;
}

/**
 * Params envelope of `SocketHandler.closed`.
 *
 * @internal
 */
export interface SocketHandlerClosedParams {
  event: T.SocketClosed;
}

/**
 * Results envelope of `SocketHandler.closed`.
 *
 * @internal
 */
export interface SocketHandlerClosedResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Origin.fetch`.
 *
 * @internal
 */
export interface OriginFetchParams {
  request: T.OriginRequest;
  body?: T.ByteSource | null;
}

/**
 * Results envelope of `Origin.fetch`.
 *
 * @internal
 */
export interface OriginFetchResults {
  result: T.OriginFetchReply;
}

/**
 * Params envelope of `Origin.connect`.
 *
 * @internal
 */
export interface OriginConnectParams {
  request: T.OriginRequest;
  attachment: Uint8Array;
}

/**
 * Results envelope of `Origin.connect`.
 *
 * @internal
 */
export interface OriginConnectResults {
  result: T.OriginConnectReply;
}

/**
 * Params envelope of `Ingress.start`.
 *
 * @internal
 */
export interface IngressStartParams {
}

/**
 * Results envelope of `Ingress.start`.
 *
 * @internal
 */
export interface IngressStartResults {
  result: T.IngressStartReply;
}

/**
 * Params envelope of `Ingress.health`.
 *
 * @internal
 */
export interface IngressHealthParams {
}

/**
 * Results envelope of `Ingress.health`.
 *
 * @internal
 */
export interface IngressHealthResults {
  result: T.IngressHealthReply;
}

/**
 * Params envelope of `Ingress.stop`.
 *
 * @internal
 */
export interface IngressStopParams {
}

/**
 * Results envelope of `Ingress.stop`.
 *
 * @internal
 */
export interface IngressStopResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Provisioning.provision`.
 *
 * @internal
 */
export interface ProvisioningProvisionParams {
  request: T.ProvisionRequest;
}

/**
 * Results envelope of `Provisioning.provision`.
 *
 * @internal
 */
export interface ProvisioningProvisionResults {
  result: T.ProvisionReply;
}

/**
 * Params envelope of `Provisioning.deprovision`.
 *
 * @internal
 */
export interface ProvisioningDeprovisionParams {
  request: T.DeprovisionRequest;
}

/**
 * Results envelope of `Provisioning.deprovision`.
 *
 * @internal
 */
export interface ProvisioningDeprovisionResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `ObservabilityDestination.health`.
 *
 * @internal
 */
export interface ObservabilityDestinationHealthParams {
}

/**
 * Results envelope of `ObservabilityDestination.health`.
 *
 * @internal
 */
export interface ObservabilityDestinationHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `ObservabilityDestination.logs`.
 *
 * @internal
 */
export interface ObservabilityDestinationLogsParams {
  batch: T.ObservabilityBatch;
}

/**
 * Results envelope of `ObservabilityDestination.logs`.
 *
 * @internal
 */
export interface ObservabilityDestinationLogsResults {
  result: T.ObservabilityReply;
}

/**
 * Params envelope of `ObservabilityDestination.traces`.
 *
 * @internal
 */
export interface ObservabilityDestinationTracesParams {
  batch: T.ObservabilityBatch;
}

/**
 * Results envelope of `ObservabilityDestination.traces`.
 *
 * @internal
 */
export interface ObservabilityDestinationTracesResults {
  result: T.ObservabilityReply;
}

/**
 * Params envelope of `ObservabilityDestination.metrics`.
 *
 * @internal
 */
export interface ObservabilityDestinationMetricsParams {
  batch: T.ObservabilityBatch;
}

/**
 * Results envelope of `ObservabilityDestination.metrics`.
 *
 * @internal
 */
export interface ObservabilityDestinationMetricsResults {
  result: T.ObservabilityReply;
}

/**
 * Params envelope of `ObservabilityDestination.query`.
 *
 * @internal
 */
export interface ObservabilityDestinationQueryParams {
  request: T.ObservabilityQuery;
}

/**
 * Results envelope of `ObservabilityDestination.query`.
 *
 * @internal
 */
export interface ObservabilityDestinationQueryResults {
  result: T.ObservabilityQueryReply;
}

/**
 * Params envelope of `ObservabilityDestination.hotRows`.
 *
 * @internal
 */
export interface ObservabilityDestinationHotRowsParams {
  request: T.ObservabilityHotRequest;
}

/**
 * Results envelope of `ObservabilityDestination.hotRows`.
 *
 * @internal
 */
export interface ObservabilityDestinationHotRowsResults {
  result: T.ObservabilityHotReply;
}

/**
 * Params envelope of `ObservabilityDestination.dataPoints`.
 *
 * @internal
 */
export interface ObservabilityDestinationDataPointsParams {
  batch: T.ObservabilityBatch;
}

/**
 * Results envelope of `ObservabilityDestination.dataPoints`.
 *
 * @internal
 */
export interface ObservabilityDestinationDataPointsResults {
  result: T.ObservabilityReply;
}

/**
 * Params envelope of `ObservabilityDestination.tail`.
 *
 * @internal
 */
export interface ObservabilityDestinationTailParams {
  batch: T.ObservabilityBatch;
}

/**
 * Results envelope of `ObservabilityDestination.tail`.
 *
 * @internal
 */
export interface ObservabilityDestinationTailResults {
  result: T.ObservabilityReply;
}

/**
 * Params envelope of `Webhooks.url`.
 *
 * @internal
 */
export interface WebhooksUrlParams {
  name: string;
}

/**
 * Results envelope of `Webhooks.url`.
 *
 * @internal
 */
export interface WebhooksUrlResults {
  result: T.WebhookUrlReply;
}

/**
 * Params envelope of `Webhooks.pull`.
 *
 * @internal
 */
export interface WebhooksPullParams {
  request: T.WebhookPullRequest;
}

/**
 * Results envelope of `Webhooks.pull`.
 *
 * @internal
 */
export interface WebhooksPullResults {
  result: T.WebhookPullReply;
}

/**
 * Params envelope of `Webhooks.ack`.
 *
 * @internal
 */
export interface WebhooksAckParams {
  request: T.WebhookAckRequest;
}

/**
 * Results envelope of `Webhooks.ack`.
 *
 * @internal
 */
export interface WebhooksAckResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `WebhookHandler.delivered`.
 *
 * @internal
 */
export interface WebhookHandlerDeliveredParams {
  event: T.WebhookDelivered;
}

/**
 * Results envelope of `WebhookHandler.delivered`.
 *
 * @internal
 */
export interface WebhookHandlerDeliveredResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `WebhookHandler.respond`.
 *
 * @internal
 */
export interface WebhookHandlerRespondParams {
  request: T.WebhookRequest;
}

/**
 * Results envelope of `WebhookHandler.respond`.
 *
 * @internal
 */
export interface WebhookHandlerRespondResults {
  result: T.WebhookRespondReply;
}

/**
 * Params envelope of `ContentSource.login`.
 *
 * @internal
 */
export interface ContentSourceLoginParams {
  params: T.LoginParams;
}

/**
 * Results envelope of `ContentSource.login`.
 *
 * @internal
 */
export interface ContentSourceLoginResults {
  result: T.LoginReply;
}

/**
 * Params envelope of `ContentSource.scan`.
 *
 * @internal
 */
export interface ContentSourceScanParams {
  params: T.ScanParams;
}

/**
 * Results envelope of `ContentSource.scan`.
 *
 * @internal
 */
export interface ContentSourceScanResults {
  result: T.ScanReply;
}

/**
 * Params envelope of `ContentSource.fetchTitle`.
 *
 * @internal
 */
export interface ContentSourceFetchTitleParams {
  params: T.FetchTitleParams;
}

/**
 * Results envelope of `ContentSource.fetchTitle`.
 *
 * @internal
 */
export interface ContentSourceFetchTitleResults {
  result: T.FetchTitleReply;
}

/**
 * Params envelope of `ContentSource.listAccounts`.
 *
 * @internal
 */
export interface ContentSourceListAccountsParams {
}

/**
 * Results envelope of `ContentSource.listAccounts`.
 *
 * @internal
 */
export interface ContentSourceListAccountsResults {
  result: T.SourceAccountsReply;
}

/**
 * Params envelope of `ContentSource.loginStart`.
 *
 * @internal
 */
export interface ContentSourceLoginStartParams {
  params: T.LoginParams;
}

/**
 * Results envelope of `ContentSource.loginStart`.
 *
 * @internal
 */
export interface ContentSourceLoginStartResults {
  result: T.LoginStartReply;
}

/**
 * Params envelope of `ContentSource.loginComplete`.
 *
 * @internal
 */
export interface ContentSourceLoginCompleteParams {
  params: T.LoginCompleteParams;
}

/**
 * Results envelope of `ContentSource.loginComplete`.
 *
 * @internal
 */
export interface ContentSourceLoginCompleteResults {
  result: T.LoginReply;
}

/**
 * Params envelope of `ContentSource.searchCatalog`.
 *
 * @internal
 */
export interface ContentSourceSearchCatalogParams {
  params: T.SearchCatalogParams;
}

/**
 * Results envelope of `ContentSource.searchCatalog`.
 *
 * @internal
 */
export interface ContentSourceSearchCatalogResults {
  result: T.CatalogHitsReply;
}

/**
 * Params envelope of `ContentSource.expandCandidates`.
 *
 * @internal
 */
export interface ContentSourceExpandCandidatesParams {
  params: T.ExpandCandidatesParams;
}

/**
 * Results envelope of `ContentSource.expandCandidates`.
 *
 * @internal
 */
export interface ContentSourceExpandCandidatesResults {
  result: T.CatalogHitsReply;
}

/**
 * Params envelope of `ContentSource.purchaseHint`.
 *
 * @internal
 */
export interface ContentSourcePurchaseHintParams {
  params: T.PurchaseHintParams;
}

/**
 * Results envelope of `ContentSource.purchaseHint`.
 *
 * @internal
 */
export interface ContentSourcePurchaseHintResults {
  result: T.PurchaseHintReply;
}

/**
 * Params envelope of `ContentSource.listDeals`.
 *
 * @internal
 */
export interface ContentSourceListDealsParams {
  params: T.ListDealsParams;
}

/**
 * Results envelope of `ContentSource.listDeals`.
 *
 * @internal
 */
export interface ContentSourceListDealsResults {
  result: T.CatalogHitsReply;
}

/**
 * Params envelope of `ContentSource.health`.
 *
 * @internal
 */
export interface ContentSourceHealthParams {
}

/**
 * Results envelope of `ContentSource.health`.
 *
 * @internal
 */
export interface ContentSourceHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `ContentSource.diagnose`.
 *
 * @internal
 */
export interface ContentSourceDiagnoseParams {
}

/**
 * Results envelope of `ContentSource.diagnose`.
 *
 * @internal
 */
export interface ContentSourceDiagnoseResults {
  result: T.DiagnoseReply;
}

/**
 * Params envelope of `ContentSource.catalogDetail`.
 *
 * @internal
 */
export interface ContentSourceCatalogDetailParams {
  params: T.CatalogDetailParams;
}

/**
 * Results envelope of `ContentSource.catalogDetail`.
 *
 * @internal
 */
export interface ContentSourceCatalogDetailResults {
  result: T.CatalogDetailReply;
}

/**
 * Params envelope of `ContentSource.revokeAccount`.
 *
 * @internal
 */
export interface ContentSourceRevokeAccountParams {
  params: T.RevokeAccountParams;
}

/**
 * Results envelope of `ContentSource.revokeAccount`.
 *
 * @internal
 */
export interface ContentSourceRevokeAccountResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `ContentSource.purchaseHints`.
 *
 * @internal
 */
export interface ContentSourcePurchaseHintsParams {
  params: T.PurchaseHintsParams;
}

/**
 * Results envelope of `ContentSource.purchaseHints`.
 *
 * @internal
 */
export interface ContentSourcePurchaseHintsResults {
  result: T.PurchaseHintsReply;
}

/**
 * Params envelope of `ContentSource.qualityOffers`.
 *
 * @internal
 */
export interface ContentSourceQualityOffersParams {
  params: T.QualityOffersParams;
}

/**
 * Results envelope of `ContentSource.qualityOffers`.
 *
 * @internal
 */
export interface ContentSourceQualityOffersResults {
  result: T.QualityOffersReply;
}

/**
 * Params envelope of `ContentSource.refreshCredentials`.
 *
 * @internal
 */
export interface ContentSourceRefreshCredentialsParams {
  params: T.RefreshCredentialsParams;
}

/**
 * Results envelope of `ContentSource.refreshCredentials`.
 *
 * @internal
 */
export interface ContentSourceRefreshCredentialsResults {
  result: T.RefreshCredentialsReply;
}

/**
 * Params envelope of `ContentSource.loginRequest`.
 *
 * @internal
 */
export interface ContentSourceLoginRequestParams {
  params: T.SignInRequest;
}

/**
 * Results envelope of `ContentSource.loginRequest`.
 *
 * @internal
 */
export interface ContentSourceLoginRequestResults {
  result: T.SignInResponseReply;
}

/**
 * Params envelope of `ContentSource.listSeries`.
 *
 * @internal
 */
export interface ContentSourceListSeriesParams {
  params: T.ListSeriesParams;
}

/**
 * Results envelope of `ContentSource.listSeries`.
 *
 * @internal
 */
export interface ContentSourceListSeriesResults {
  result: T.EntityListingReply;
}

/**
 * Params envelope of `ContentSource.listContributor`.
 *
 * @internal
 */
export interface ContentSourceListContributorParams {
  params: T.ListContributorParams;
}

/**
 * Results envelope of `ContentSource.listContributor`.
 *
 * @internal
 */
export interface ContentSourceListContributorResults {
  result: T.EntityListingReply;
}

/**
 * Params envelope of `ContentSource.listFeeds`.
 *
 * @internal
 */
export interface ContentSourceListFeedsParams {
}

/**
 * Results envelope of `ContentSource.listFeeds`.
 *
 * @internal
 */
export interface ContentSourceListFeedsResults {
  result: T.FeedListReply;
}

/**
 * Params envelope of `ContentSource.readFeed`.
 *
 * @internal
 */
export interface ContentSourceReadFeedParams {
  params: T.ReadFeedParams;
}

/**
 * Results envelope of `ContentSource.readFeed`.
 *
 * @internal
 */
export interface ContentSourceReadFeedResults {
  result: T.FeedPageReply;
}

/**
 * Params envelope of `ContentSource.readPersonalState`.
 *
 * @internal
 */
export interface ContentSourceReadPersonalStateParams {
  params: T.ReadPersonalStateParams;
}

/**
 * Results envelope of `ContentSource.readPersonalState`.
 *
 * @internal
 */
export interface ContentSourceReadPersonalStateResults {
  result: T.ReadPersonalStateReply;
}

/**
 * Params envelope of `ContentSource.writePersonalState`.
 *
 * @internal
 */
export interface ContentSourceWritePersonalStateParams {
  params: T.WritePersonalStateParams;
}

/**
 * Results envelope of `ContentSource.writePersonalState`.
 *
 * @internal
 */
export interface ContentSourceWritePersonalStateResults {
  result: T.WritePersonalStateReply;
}

/**
 * Params envelope of `ContentSource.listWantedTitles`.
 *
 * @internal
 */
export interface ContentSourceListWantedTitlesParams {
  params: T.ListWantedTitlesParams;
}

/**
 * Results envelope of `ContentSource.listWantedTitles`.
 *
 * @internal
 */
export interface ContentSourceListWantedTitlesResults {
  result: T.WantedTitlesReply;
}

/**
 * Params envelope of `RemoteLibrary.health`.
 *
 * @internal
 */
export interface RemoteLibraryHealthParams {
}

/**
 * Results envelope of `RemoteLibrary.health`.
 *
 * @internal
 */
export interface RemoteLibraryHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `RemoteLibrary.start`.
 *
 * @internal
 */
export interface RemoteLibraryStartParams {
}

/**
 * Results envelope of `RemoteLibrary.start`.
 *
 * @internal
 */
export interface RemoteLibraryStartResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `RemoteLibrary.stop`.
 *
 * @internal
 */
export interface RemoteLibraryStopParams {
}

/**
 * Results envelope of `RemoteLibrary.stop`.
 *
 * @internal
 */
export interface RemoteLibraryStopResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `RemoteLibrary.diagnose`.
 *
 * @internal
 */
export interface RemoteLibraryDiagnoseParams {
}

/**
 * Results envelope of `RemoteLibrary.diagnose`.
 *
 * @internal
 */
export interface RemoteLibraryDiagnoseResults {
  result: T.DiagnoseReply;
}

/**
 * Params envelope of `RemoteLibrary.scanLibrary`.
 *
 * @internal
 */
export interface RemoteLibraryScanLibraryParams {
  params: T.ScanLibraryParams;
}

/**
 * Results envelope of `RemoteLibrary.scanLibrary`.
 *
 * @internal
 */
export interface RemoteLibraryScanLibraryResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `RemoteLibrary.syncListening`.
 *
 * @internal
 */
export interface RemoteLibrarySyncListeningParams {
}

/**
 * Results envelope of `RemoteLibrary.syncListening`.
 *
 * @internal
 */
export interface RemoteLibrarySyncListeningResults {
  result: T.SyncListeningReply;
}

/**
 * Params envelope of `RemoteLibrary.pollEvents`.
 *
 * @internal
 */
export interface RemoteLibraryPollEventsParams {
  params: T.EventPollParams;
}

/**
 * Results envelope of `RemoteLibrary.pollEvents`.
 *
 * @internal
 */
export interface RemoteLibraryPollEventsResults {
  result: T.EventPollReply;
}

/**
 * Params envelope of `RemoteLibrary.ackEvents`.
 *
 * @internal
 */
export interface RemoteLibraryAckEventsParams {
  params: T.EventAckParams;
}

/**
 * Results envelope of `RemoteLibrary.ackEvents`.
 *
 * @internal
 */
export interface RemoteLibraryAckEventsResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `RemoteLibrary.listeningSessions`.
 *
 * @internal
 */
export interface RemoteLibraryListeningSessionsParams {
  params: T.ListeningSessionsParams;
}

/**
 * Results envelope of `RemoteLibrary.listeningSessions`.
 *
 * @internal
 */
export interface RemoteLibraryListeningSessionsResults {
  result: T.ListeningSessionsReply;
}

/**
 * Params envelope of `PluginCli.describe`.
 *
 * @internal
 */
export interface PluginCliDescribeParams {
}

/**
 * Results envelope of `PluginCli.describe`.
 *
 * @internal
 */
export interface PluginCliDescribeResults {
  result: T.CliSchemaReply;
}

/**
 * Params envelope of `PluginCli.invoke`.
 *
 * @internal
 */
export interface PluginCliInvokeParams {
  params: T.CliInvokeParams;
}

/**
 * Results envelope of `PluginCli.invoke`.
 *
 * @internal
 */
export interface PluginCliInvokeResults {
  result: T.CliInvokeReply;
}

/**
 * Params envelope of `Oidc.clients`.
 *
 * @internal
 */
export interface OidcClientsParams {
}

/**
 * Results envelope of `Oidc.clients`.
 *
 * @internal
 */
export interface OidcClientsResults {
  result: T.OidcClientsReply;
}

/**
 * Params envelope of `Oidc.authenticateUser`.
 *
 * @internal
 */
export interface OidcAuthenticateUserParams {
  params: T.AuthenticateUserParams;
}

/**
 * Results envelope of `Oidc.authenticateUser`.
 *
 * @internal
 */
export interface OidcAuthenticateUserResults {
  result: T.ExternalUserReply;
}

/**
 * Params envelope of `MetadataProvider.health`.
 *
 * @internal
 */
export interface MetadataProviderHealthParams {
}

/**
 * Results envelope of `MetadataProvider.health`.
 *
 * @internal
 */
export interface MetadataProviderHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `MetadataProvider.lookup`.
 *
 * @internal
 */
export interface MetadataProviderLookupParams {
  params: T.MetadataLookupParams;
}

/**
 * Results envelope of `MetadataProvider.lookup`.
 *
 * @internal
 */
export interface MetadataProviderLookupResults {
  result: T.MetadataRecordsReply;
}

/**
 * Params envelope of `MetadataProvider.search`.
 *
 * @internal
 */
export interface MetadataProviderSearchParams {
  params: T.MetadataSearchParams;
}

/**
 * Results envelope of `MetadataProvider.search`.
 *
 * @internal
 */
export interface MetadataProviderSearchResults {
  result: T.MetadataRecordsReply;
}

/**
 * Params envelope of `MetadataProvider.chapters`.
 *
 * @internal
 */
export interface MetadataProviderChaptersParams {
  params: T.MetadataChaptersParams;
}

/**
 * Results envelope of `MetadataProvider.chapters`.
 *
 * @internal
 */
export interface MetadataProviderChaptersResults {
  result: T.MetadataChaptersReply;
}

/**
 * Params envelope of `MetadataProvider.editions`.
 *
 * @internal
 */
export interface MetadataProviderEditionsParams {
  params: T.MetadataEditionsParams;
}

/**
 * Results envelope of `MetadataProvider.editions`.
 *
 * @internal
 */
export interface MetadataProviderEditionsResults {
  result: T.MetadataEditionsReply;
}

/**
 * Params envelope of `MetadataProvider.passages`.
 *
 * @internal
 */
export interface MetadataProviderPassagesParams {
  params: T.MetadataPassagesParams;
}

/**
 * Results envelope of `MetadataProvider.passages`.
 *
 * @internal
 */
export interface MetadataProviderPassagesResults {
  result: T.MetadataPassagesReply;
}

/**
 * Params envelope of `MetadataProvider.person`.
 *
 * @internal
 */
export interface MetadataProviderPersonParams {
  params: T.MetadataPersonParams;
}

/**
 * Results envelope of `MetadataProvider.person`.
 *
 * @internal
 */
export interface MetadataProviderPersonResults {
  result: T.MetadataPersonReply;
}

/**
 * Params envelope of `MediaDownloader.health`.
 *
 * @internal
 */
export interface MediaDownloaderHealthParams {
}

/**
 * Results envelope of `MediaDownloader.health`.
 *
 * @internal
 */
export interface MediaDownloaderHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `MediaDownloader.downloadMedia`.
 *
 * @internal
 */
export interface MediaDownloaderDownloadMediaParams {
  params: T.MediaDownloadParams;
  sink?: T.Destination | null;
}

/**
 * Results envelope of `MediaDownloader.downloadMedia`.
 *
 * @internal
 */
export interface MediaDownloaderDownloadMediaResults {
  result: T.DownloadResultsReply;
}

/**
 * Params envelope of `MetadataFiles.health`.
 *
 * @internal
 */
export interface MetadataFilesHealthParams {
}

/**
 * Results envelope of `MetadataFiles.health`.
 *
 * @internal
 */
export interface MetadataFilesHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `MetadataFiles.parse`.
 *
 * @internal
 */
export interface MetadataFilesParseParams {
  params: T.MetadataFileParseParams;
}

/**
 * Results envelope of `MetadataFiles.parse`.
 *
 * @internal
 */
export interface MetadataFilesParseResults {
  result: T.MetadataFileParseReply;
}

/**
 * Params envelope of `MetadataFiles.render`.
 *
 * @internal
 */
export interface MetadataFilesRenderParams {
  params: T.MetadataFileRenderParams;
}

/**
 * Results envelope of `MetadataFiles.render`.
 *
 * @internal
 */
export interface MetadataFilesRenderResults {
  result: T.MetadataFileRenderReply;
}

/**
 * Params envelope of `Notifier.health`.
 *
 * @internal
 */
export interface NotifierHealthParams {
}

/**
 * Results envelope of `Notifier.health`.
 *
 * @internal
 */
export interface NotifierHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `Notifier.send`.
 *
 * @internal
 */
export interface NotifierSendParams {
  params: T.NotifySendParams;
}

/**
 * Results envelope of `Notifier.send`.
 *
 * @internal
 */
export interface NotifierSendResults {
  result: T.NotifySendReply;
}

/**
 * Params envelope of `Notifier.validateDestination`.
 *
 * @internal
 */
export interface NotifierValidateDestinationParams {
  params: T.NotifyValidateParams;
}

/**
 * Results envelope of `Notifier.validateDestination`.
 *
 * @internal
 */
export interface NotifierValidateDestinationResults {
  result: T.NotifyValidateReply;
}

/**
 * Params envelope of `Notifier.checkDeliverability`.
 *
 * @internal
 */
export interface NotifierCheckDeliverabilityParams {
  params: T.NotifyDeliverabilityParams;
}

/**
 * Results envelope of `Notifier.checkDeliverability`.
 *
 * @internal
 */
export interface NotifierCheckDeliverabilityResults {
  result: T.NotifyDeliverabilityReply;
}

/**
 * Params envelope of `NotificationRaiser.raise`.
 *
 * @internal
 */
export interface NotificationRaiserRaiseParams {
  params: T.NotifyRaiseParams;
}

/**
 * Results envelope of `NotificationRaiser.raise`.
 *
 * @internal
 */
export interface NotificationRaiserRaiseResults {
  result: T.NotifyRaiseReply;
}

/**
 * Params envelope of `NotificationRaiser.report`.
 *
 * @internal
 */
export interface NotificationRaiserReportParams {
  params: T.NotifyReportParams;
}

/**
 * Results envelope of `NotificationRaiser.report`.
 *
 * @internal
 */
export interface NotificationRaiserReportResults {
  result: T.NotifyReportReply;
}

/**
 * Params envelope of `AiModels.health`.
 *
 * @internal
 */
export interface AiModelsHealthParams {
}

/**
 * Results envelope of `AiModels.health`.
 *
 * @internal
 */
export interface AiModelsHealthResults {
  result: T.HealthReply;
}

/**
 * Params envelope of `AiModels.models`.
 *
 * @internal
 */
export interface AiModelsModelsParams {
}

/**
 * Results envelope of `AiModels.models`.
 *
 * @internal
 */
export interface AiModelsModelsResults {
  result: T.AiModelsReply;
}

/**
 * Params envelope of `AiModels.run`.
 *
 * @internal
 */
export interface AiModelsRunParams {
  params: T.AiRunParams;
}

/**
 * Results envelope of `AiModels.run`.
 *
 * @internal
 */
export interface AiModelsRunResults {
  result: T.AiRunReply;
}

/**
 * Params envelope of `AiRunner.run`.
 *
 * @internal
 */
export interface AiRunnerRunParams {
  params: T.AiRunParams;
}

/**
 * Results envelope of `AiRunner.run`.
 *
 * @internal
 */
export interface AiRunnerRunResults {
  result: T.AiRunReply;
}

/**
 * Params envelope of `Activity.list`.
 *
 * @internal
 */
export interface ActivityListParams {
  params: T.ActivityQuery;
}

/**
 * Results envelope of `Activity.list`.
 *
 * @internal
 */
export interface ActivityListResults {
  result: T.ActivityListReply;
}

/**
 * Params envelope of `Activity.change`.
 *
 * @internal
 */
export interface ActivityChangeParams {
  params: T.ActivityEdit;
}

/**
 * Results envelope of `Activity.change`.
 *
 * @internal
 */
export interface ActivityChangeResults {
  result: T.ActivityChangeReply;
}

/**
 * Params envelope of `Patrons.list`.
 *
 * @internal
 */
export interface PatronsListParams {
  params: T.PatronListParams;
}

/**
 * Results envelope of `Patrons.list`.
 *
 * @internal
 */
export interface PatronsListResults {
  result: T.PatronListReply;
}

/**
 * Params envelope of `Patrons.linkUrl`.
 *
 * @internal
 */
export interface PatronsLinkUrlParams {
  params: T.PatronLinkParams;
}

/**
 * Results envelope of `Patrons.linkUrl`.
 *
 * @internal
 */
export interface PatronsLinkUrlResults {
  result: T.PatronLinkUrlReply;
}

/**
 * Params envelope of `Patrons.linked`.
 *
 * @internal
 */
export interface PatronsLinkedParams {
  externalId: string;
}

/**
 * Results envelope of `Patrons.linked`.
 *
 * @internal
 */
export interface PatronsLinkedResults {
  result: T.PatronLinkedReply;
}

/**
 * Params envelope of `Patrons.unlink`.
 *
 * @internal
 */
export interface PatronsUnlinkParams {
  externalId: string;
}

/**
 * Results envelope of `Patrons.unlink`.
 *
 * @internal
 */
export interface PatronsUnlinkResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `Patrons.redeemCode`.
 *
 * @internal
 */
export interface PatronsRedeemCodeParams {
  params: T.RedeemCodeParams;
}

/**
 * Results envelope of `Patrons.redeemCode`.
 *
 * @internal
 */
export interface PatronsRedeemCodeResults {
  result: T.RedeemCodeReply;
}

/**
 * Params envelope of `Library.search`.
 *
 * @internal
 */
export interface LibrarySearchParams {
  params: T.BookSearch;
}

/**
 * Results envelope of `Library.search`.
 *
 * @internal
 */
export interface LibrarySearchResults {
  result: T.BookPageReply;
}

/**
 * Params envelope of `Library.get`.
 *
 * @internal
 */
export interface LibraryGetParams {
  params: T.BookLookup;
}

/**
 * Results envelope of `Library.get`.
 *
 * @internal
 */
export interface LibraryGetResults {
  result: T.LibraryBookReply;
}

/**
 * Params envelope of `Library.names`.
 *
 * @internal
 */
export interface LibraryNamesParams {
  params: T.NameQuery;
}

/**
 * Results envelope of `Library.names`.
 *
 * @internal
 */
export interface LibraryNamesResults {
  result: T.NamePageReply;
}

/**
 * Params envelope of `Library.downloads`.
 *
 * @internal
 */
export interface LibraryDownloadsParams {
  params: T.DownloadQuery;
}

/**
 * Results envelope of `Library.downloads`.
 *
 * @internal
 */
export interface LibraryDownloadsResults {
  result: T.DownloadPageReply;
}

/**
 * Params envelope of `Library.requestDownload`.
 *
 * @internal
 */
export interface LibraryRequestDownloadParams {
  params: T.DownloadAsk;
}

/**
 * Results envelope of `Library.requestDownload`.
 *
 * @internal
 */
export interface LibraryRequestDownloadResults {
  result: T.DownloadAskReply;
}

/**
 * Params envelope of `Library.holdings`.
 *
 * @internal
 */
export interface LibraryHoldingsParams {
  params: T.HoldingQuery;
}

/**
 * Results envelope of `Library.holdings`.
 *
 * @internal
 */
export interface LibraryHoldingsResults {
  result: T.HoldingPageReply;
}

/**
 * Params envelope of `Library.fingerprints`.
 *
 * @internal
 */
export interface LibraryFingerprintsParams {
  params: T.FingerprintQuery;
}

/**
 * Results envelope of `Library.fingerprints`.
 *
 * @internal
 */
export interface LibraryFingerprintsResults {
  result: T.FingerprintPageReply;
}

/**
 * Params envelope of `Library.fingerprint`.
 *
 * @internal
 */
export interface LibraryFingerprintParams {
  params: T.FingerprintRead;
}

/**
 * Results envelope of `Library.fingerprint`.
 *
 * @internal
 */
export interface LibraryFingerprintResults {
  result: T.FingerprintBytesReply;
}

/**
 * Params envelope of `Library.listings`.
 *
 * @internal
 */
export interface LibraryListingsParams {
  params: T.ListingQuery;
}

/**
 * Results envelope of `Library.listings`.
 *
 * @internal
 */
export interface LibraryListingsResults {
  result: T.ListingPageReply;
}

/**
 * Params envelope of `Discover.search`.
 *
 * @internal
 */
export interface DiscoverSearchParams {
  params: T.StoreSearch;
}

/**
 * Results envelope of `Discover.search`.
 *
 * @internal
 */
export interface DiscoverSearchResults {
  result: T.StoreBookPageReply;
}

/**
 * Params envelope of `Discover.shelves`.
 *
 * @internal
 */
export interface DiscoverShelvesParams {
  patronId: string;
}

/**
 * Results envelope of `Discover.shelves`.
 *
 * @internal
 */
export interface DiscoverShelvesResults {
  result: T.ShelfListReply;
}

/**
 * Params envelope of `Discover.shelf`.
 *
 * @internal
 */
export interface DiscoverShelfParams {
  params: T.ShelfQuery;
}

/**
 * Results envelope of `Discover.shelf`.
 *
 * @internal
 */
export interface DiscoverShelfResults {
  result: T.StoreBookPageReply;
}

/**
 * Params envelope of `Discover.matches`.
 *
 * @internal
 */
export interface DiscoverMatchesParams {
  params: T.MatchQuery;
}

/**
 * Results envelope of `Discover.matches`.
 *
 * @internal
 */
export interface DiscoverMatchesResults {
  result: T.BookMatchesReply;
}

/**
 * Params envelope of `Database.openSession`.
 *
 * @internal
 */
export interface DatabaseOpenSessionParams {
}

/**
 * Results envelope of `Database.openSession`.
 *
 * @internal
 */
export interface DatabaseOpenSessionResults {
  result: T.AdapterSessionReply;
}

/**
 * Params envelope of `Database.dropUnit`.
 *
 * @internal
 */
export interface DatabaseDropUnitParams {
  unitRef: string;
}

/**
 * Results envelope of `Database.dropUnit`.
 *
 * @internal
 */
export interface DatabaseDropUnitResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.capabilities`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCapabilitiesParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.capabilities`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCapabilitiesResults {
  result: T.DbCapabilitiesReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.execute`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExecuteParams {
  request: T.AdapterExecuteRequest;
}

/**
 * Results envelope of `AdapterDatabaseSession.execute`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExecuteResults {
  result: T.ExecuteResultReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.close`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCloseParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.close`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCloseResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.bootstrap`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionBootstrapParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.bootstrap`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionBootstrapResults {
  result: T.DbBootstrapReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.exportIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExportIdentityParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.exportIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExportIdentityResults {
  result: T.IdentityExportReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.importIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionImportIdentityParams {
  rows: T.IdentityHighWater[];
}

/**
 * Results envelope of `AdapterDatabaseSession.importIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionImportIdentityResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.listUserRelations`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionListUserRelationsParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.listUserRelations`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionListUserRelationsResults {
  result: T.UserRelationsReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.prepareUnitRestore`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionPrepareUnitRestoreParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.prepareUnitRestore`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionPrepareUnitRestoreResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.dropUserRelations`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionDropUserRelationsParams {
  names: string[];
}

/**
 * Results envelope of `AdapterDatabaseSession.dropUserRelations`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionDropUserRelationsResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.assertRestoreConstraints`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionAssertRestoreConstraintsParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.assertRestoreConstraints`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionAssertRestoreConstraintsResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.executeStreamed`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExecuteStreamedParams {
  request: T.AdapterExecuteRequest;
}

/**
 * Results envelope of `AdapterDatabaseSession.executeStreamed`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExecuteStreamedResults {
  result: T.ExecuteStreamReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.openReadView`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionOpenReadViewParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.openReadView`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionOpenReadViewResults {
  result: T.DbUnitHandleReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.openStagedUnit`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionOpenStagedUnitParams {
}

/**
 * Results envelope of `AdapterDatabaseSession.openStagedUnit`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionOpenStagedUnitResults {
  result: T.DbUnitHandleReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.executeOnHandle`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExecuteOnHandleParams {
  handle: string;
  request: T.AdapterExecuteRequest;
}

/**
 * Results envelope of `AdapterDatabaseSession.executeOnHandle`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExecuteOnHandleResults {
  result: T.ExecuteResultReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.exportHandleIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExportHandleIdentityParams {
  handle: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.exportHandleIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionExportHandleIdentityResults {
  result: T.IdentityExportReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.importHandleIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionImportHandleIdentityParams {
  handle: string;
  rows: T.IdentityHighWater[];
}

/**
 * Results envelope of `AdapterDatabaseSession.importHandleIdentity`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionImportHandleIdentityResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.assertHandleConstraints`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionAssertHandleConstraintsParams {
  handle: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.assertHandleConstraints`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionAssertHandleConstraintsResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.commitStagedUnit`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCommitStagedUnitParams {
  handle: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.commitStagedUnit`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCommitStagedUnitResults {
  result: T.StagedUnitCommitReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.closeHandle`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCloseHandleParams {
  handle: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.closeHandle`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCloseHandleResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.subscribe`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionSubscribeParams {
  channels: string[];
}

/**
 * Results envelope of `AdapterDatabaseSession.subscribe`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionSubscribeResults {
  result: T.DbSubscriptionReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.awaitNotifications`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionAwaitNotificationsParams {
  subscription: string;
  waitMs: number;
}

/**
 * Results envelope of `AdapterDatabaseSession.awaitNotifications`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionAwaitNotificationsResults {
  result: T.DbNotificationsReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.unsubscribe`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionUnsubscribeParams {
  subscription: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.unsubscribe`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionUnsubscribeResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.openSnapshot`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionOpenSnapshotParams {
  lifetimeMillis: number;
}

/**
 * Results envelope of `AdapterDatabaseSession.openSnapshot`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionOpenSnapshotResults {
  result: T.DbUnitHandleReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.beginTransaction`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionBeginTransactionParams {
  lifetimeMillis: number;
  label: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.beginTransaction`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionBeginTransactionResults {
  result: T.DbUnitHandleReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.commitTransaction`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCommitTransactionParams {
  handle: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.commitTransaction`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionCommitTransactionResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `AdapterDatabaseSession.rollbackTransaction`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionRollbackTransactionParams {
  handle: string;
}

/**
 * Results envelope of `AdapterDatabaseSession.rollbackTransaction`.
 *
 * @internal
 */
export interface AdapterDatabaseSessionRollbackTransactionResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `GuestDatabase.execute`.
 *
 * @internal
 */
export interface GuestDatabaseExecuteParams {
  request: T.ExecuteRequest;
}

/**
 * Results envelope of `GuestDatabase.execute`.
 *
 * @internal
 */
export interface GuestDatabaseExecuteResults {
  result: T.ExecuteResultReply;
}

/**
 * Params envelope of `GuestDatabase.close`.
 *
 * @internal
 */
export interface GuestDatabaseCloseParams {
}

/**
 * Results envelope of `GuestDatabase.close`.
 *
 * @internal
 */
export interface GuestDatabaseCloseResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `GuestDatabase.limits`.
 *
 * @internal
 */
export interface GuestDatabaseLimitsParams {
}

/**
 * Results envelope of `GuestDatabase.limits`.
 *
 * @internal
 */
export interface GuestDatabaseLimitsResults {
  result: T.DbCapabilitiesReply;
}

/**
 * Params envelope of `GuestDatabase.executeStreamed`.
 *
 * @internal
 */
export interface GuestDatabaseExecuteStreamedParams {
  request: T.ExecuteRequest;
}

/**
 * Results envelope of `GuestDatabase.executeStreamed`.
 *
 * @internal
 */
export interface GuestDatabaseExecuteStreamedResults {
  result: T.ExecuteStreamReply;
}

/**
 * Params envelope of `PluginWorker.describe`.
 *
 * @internal
 */
export interface PluginWorkerDescribeParams {
}

/**
 * Results envelope of `PluginWorker.describe`.
 *
 * @internal
 */
export interface PluginWorkerDescribeResults {
  result: T.DescribeReply;
}

/**
 * Params envelope of `PluginWorker.open`.
 *
 * @internal
 */
export interface PluginWorkerOpenParams {
  invocation: T.Invocation;
  bindings: T.Bindings;
}

/**
 * Results envelope of `PluginWorker.open`.
 *
 * @internal
 */
export interface PluginWorkerOpenResults {
  result: T.EntrypointsReply;
}

/**
 * Params envelope of `PluginWorker.shutdown`.
 *
 * @internal
 */
export interface PluginWorkerShutdownParams {
}

/**
 * Results envelope of `PluginWorker.shutdown`.
 *
 * @internal
 */
export interface PluginWorkerShutdownResults {
  result: T.EmptyReply;
}

/**
 * Params envelope of `PluginWorker.databaseMigrations`.
 *
 * @internal
 */
export interface PluginWorkerDatabaseMigrationsParams {
  binding: string;
}

/**
 * Results envelope of `PluginWorker.databaseMigrations`.
 *
 * @internal
 */
export interface PluginWorkerDatabaseMigrationsResults {
  result: T.PluginMigrationsReply;
}

/**
 * Wire codec for `ScalarLimits` (2 data words, 0 pointers).
 *
 * @internal
 */
export const ScalarLimitsCodec: StructCodec<T.ScalarLimits> = {
  dataWords: 2,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.maxScalarBytes ?? 0);
    s.setUint32(1, v.maxStreamWindowBytes ?? 0);
    s.setUint32(2, v.maxListPage ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      maxScalarBytes: s.getUint32(0),
      maxStreamWindowBytes: s.getUint32(1),
      maxListPage: s.getUint32(2),
    };
  },
};

/**
 * Wire codec for `PluginError` (0 data words, 3 pointers).
 *
 * @internal
 */
export const PluginErrorCodec: StructCodec<T.PluginError> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.code ?? "");
    s.setText(1, v.message ?? "");
    s.setText(2, v.details ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      code: s.getText(0),
      message: s.getText(1),
      details: s.getText(2),
    };
  },
};

/**
 * Wire codec for `ObjectMetadata` (2 data words, 6 pointers).
 *
 * @internal
 */
export const ObjectMetadataCodec: StructCodec<T.ObjectMetadata> = {
  dataWords: 2,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.size ?? 0));
    s.setText(1, v.contentType ?? "");
    s.setText(2, v.etag ?? "");
    s.setData(3, v.sha256 ?? EMPTY_BYTES);
    s.setUint64(1, BigInt(v.modifiedAtMs ?? 0));
    s.setText(4, v.versionId ?? "");
    s.setText(5, v.signature ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      size: Number(s.getUint64(0)),
      contentType: s.getText(1),
      etag: s.getText(2),
      sha256: s.getData(3),
      modifiedAtMs: Number(s.getUint64(1)),
      versionId: s.getText(4),
      signature: s.getText(5),
    };
  },
};

/**
 * Wire codec for `ObjectInfo` (2 data words, 4 pointers).
 *
 * @internal
 */
export const ObjectInfoCodec: StructCodec<T.ObjectInfo> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.size ?? 0));
    s.setText(1, v.etag ?? "");
    s.setUint64(1, BigInt(v.modifiedAtMs ?? 0));
    s.setText(2, v.versionId ?? "");
    s.setText(3, v.signature ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      size: Number(s.getUint64(0)),
      etag: s.getText(1),
      modifiedAtMs: Number(s.getUint64(1)),
      versionId: s.getText(2),
      signature: s.getText(3),
    };
  },
};

/**
 * Wire codec for `ListOptions` (2 data words, 2 pointers).
 *
 * @internal
 */
export const ListOptionsCodec: StructCodec<T.ListOptions> = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.prefix ?? "");
    s.setText(1, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
    s.setBool(32, v.withSignatures ?? false);
    s.setUint64(1, BigInt(v.modifiedSinceMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      prefix: s.getText(0),
      cursor: s.getText(1),
      limit: s.getUint32(0),
      withSignatures: s.getBool(32),
      modifiedSinceMs: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `ListPage` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ListPageCodec: StructCodec<T.ListPage> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.objects ?? [];
      const items = s.initStructList(0, list.length, 2, 4);
      for (let i = 0; i < items.length; i++) {
        ObjectInfoCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    s.setBool(0, v.signaturesIncluded ?? false);
    s.setBool(1, v.modifiedSinceApplied ?? false);
  },
  read(s, caps) {
    return {
      objects: s.getStructList(0, 2, 4).map((item) => ObjectInfoCodec.read(item, caps)),
      nextCursor: s.getText(1),
      signaturesIncluded: s.getBool(0),
      modifiedSinceApplied: s.getBool(1),
    };
  },
};

/**
 * Wire codec for `ByteRange` (2 data words, 0 pointers).
 *
 * @internal
 */
export const ByteRangeCodec: StructCodec<T.ByteRange> = {
  dataWords: 2,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.offset ?? 0));
    s.setUint64(1, BigInt(v.length ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      offset: Number(s.getUint64(0)),
      length: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `ReadOptions` (0 data words, 1 pointers).
 *
 * @internal
 */
export const ReadOptionsCodec: StructCodec<T.ReadOptions> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.range != null) {
      ByteRangeCodec.write(s.initStruct(0, 2, 0), v.range, caps);
    }
  },
  read(s, caps) {
    return {
      range: ByteRangeCodec.read(s.getStruct(0, 2, 0), caps),
    };
  },
};

/**
 * Wire codec for `WriteOptions` (2 data words, 4 pointers).
 *
 * @internal
 */
export const WriteOptionsCodec: StructCodec<T.WriteOptions> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.contentType ?? "");
    s.setUint64(0, BigInt(v.contentLength ?? 0));
    s.setData(1, v.sha256 ?? EMPTY_BYTES);
    s.setText(2, v.commitToken ?? "");
    s.setBool(64, v.stageOnly ?? false);
    s.setText(3, v.ifMatch ?? "");
    s.setBool(65, v.ifNoneMatch ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      contentType: s.getText(0),
      contentLength: Number(s.getUint64(0)),
      sha256: s.getData(1),
      commitToken: s.getText(2),
      stageOnly: s.getBool(64),
      ifMatch: s.getText(3),
      ifNoneMatch: s.getBool(65),
    };
  },
};

/**
 * Wire codec for `PutResult` (3 data words, 5 pointers).
 *
 * @internal
 */
export const PutResultCodec: StructCodec<T.PutResult> = {
  dataWords: 3,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.bytesWritten ?? 0));
    s.setText(1, v.etag ?? "");
    s.setData(2, v.sha256 ?? EMPTY_BYTES);
    s.setUint64(1, BigInt(v.modifiedAtMs ?? 0));
    s.setText(3, v.versionId ?? "");
    s.setText(4, v.signature ?? "");
    s.setBool(128, v.conditionCheckedFirst ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      bytesWritten: Number(s.getUint64(0)),
      etag: s.getText(1),
      sha256: s.getData(2),
      modifiedAtMs: Number(s.getUint64(1)),
      versionId: s.getText(3),
      signature: s.getText(4),
      conditionCheckedFirst: s.getBool(128),
    };
  },
};

/**
 * Wire codec for `CopyResult` (1 data words, 0 pointers).
 *
 * @internal
 */
export const CopyResultCodec: StructCodec<T.CopyResult> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.bytesCopied ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      bytesCopied: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `MoveOptions` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MoveOptionsCodec: StructCodec<T.MoveOptions> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.noOverwrite ?? false);
    s.setText(0, v.ifSourceMatch ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      noOverwrite: s.getBool(0),
      ifSourceMatch: s.getText(0),
    };
  },
};

/**
 * Wire codec for `MoveResult` (1 data words, 0 pointers).
 *
 * @internal
 */
export const MoveResultCodec: StructCodec<T.MoveResult> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.atomic ?? false);
    s.setBool(1, v.alreadyMoved ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      atomic: s.getBool(0),
      alreadyMoved: s.getBool(1),
    };
  },
};

/**
 * Wire codec for `KeyPair` (0 data words, 2 pointers).
 *
 * @internal
 */
export const KeyPairCodec: StructCodec<T.KeyPair> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.from ?? "");
    s.setText(1, v.to ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      from: s.getText(0),
      to: s.getText(1),
    };
  },
};

/**
 * Wire codec for `MoveManyTarget` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MoveManyTargetCodec: StructCodec<T.MoveManyTarget> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "pairs":
        s.setUint16(0, 0);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 0, 2);
          for (let i = 0; i < items.length; i++) {
            KeyPairCodec.write(items[i]!, list[i]!, caps);
          }
        }
        break;
      case "prefix":
        s.setUint16(0, 1);
        if (v.value != null) {
          KeyPairCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MoveManyTarget", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "pairs", value: s.getStructList(0, 0, 2).map((item) => KeyPairCodec.read(item, caps)) };
      case 1:
        return { kind: "prefix", value: KeyPairCodec.read(s.getStruct(0, 0, 2), caps) };
      default:
        throw unknownUnion("MoveManyTarget", disc);
    }
  },
};

/**
 * Wire codec for `MoveManyRequest` (1 data words, 3 pointers).
 *
 * @internal
 */
export const MoveManyRequestCodec: StructCodec<T.MoveManyRequest> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.target != null) {
      MoveManyTargetCodec.write(s.initStruct(0, 1, 1), v.target, caps);
    }
    s.setText(1, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
    if (v.options != null) {
      MoveOptionsCodec.write(s.initStruct(2, 1, 1), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      target: MoveManyTargetCodec.read(s.getStruct(0, 1, 1), caps),
      cursor: s.getText(1),
      limit: s.getUint32(0),
      options: MoveOptionsCodec.read(s.getStruct(2, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for `KeyOutcome` (0 data words, 2 pointers).
 *
 * @internal
 */
export const KeyOutcomeCodec: StructCodec<T.KeyOutcome> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    if (v.error != null) {
      PluginErrorCodec.write(s.initStruct(1, 0, 3), v.error, caps);
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      error: PluginErrorCodec.read(s.getStruct(1, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for `MoveManyPage` (2 data words, 2 pointers).
 *
 * @internal
 */
export const MoveManyPageCodec: StructCodec<T.MoveManyPage> = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        KeyOutcomeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    s.setBool(0, v.atomic ?? false);
    s.setUint64(1, BigInt(v.objectsMoved ?? 0));
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 0, 2).map((item) => KeyOutcomeCodec.read(item, caps)),
      nextCursor: s.getText(1),
      atomic: s.getBool(0),
      objectsMoved: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `DeleteManyResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DeleteManyResultCodec: StructCodec<T.DeleteManyResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        KeyOutcomeCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 0, 2).map((item) => KeyOutcomeCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `HeadManyResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const HeadManyResultCodec: StructCodec<T.HeadManyResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.objects ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        HeadOkCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      objects: s.getStructList(0, 1, 1).map((item) => HeadOkCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `TranslateKeysResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const TranslateKeysResultCodec: StructCodec<T.TranslateKeysResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for `ChangesRequest` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ChangesRequestCodec: StructCodec<T.ChangesRequest> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      cursor: s.getText(0),
      limit: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `ObjectChange` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ObjectChangeCodec: StructCodec<T.ObjectChange> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    s.setUint16(0, ord(A.OBJECT_CHANGE_KINDS, v.kind ?? A.OBJECT_CHANGE_KINDS[0]!, "ObjectChangeKind"));
    if (v.info != null) {
      ObjectInfoCodec.write(s.initStruct(1, 2, 4), v.info, caps);
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      kind: fromOrdOr(A.OBJECT_CHANGE_KINDS, s.getUint16(0), "changed"),
      info: ObjectInfoCodec.read(s.getStruct(1, 2, 4), caps),
    };
  },
};

/**
 * Wire codec for `ChangesPage` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ChangesPageCodec: StructCodec<T.ChangesPage> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.changes ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        ObjectChangeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.cursor ?? "");
    s.setBool(0, v.more ?? false);
    s.setBool(1, v.complete ?? false);
    s.setBool(2, v.liveWatch ?? false);
    s.setBool(3, v.feedOff ?? false);
  },
  read(s, caps) {
    return {
      changes: s.getStructList(0, 1, 2).map((item) => ObjectChangeCodec.read(item, caps)),
      cursor: s.getText(1),
      more: s.getBool(0),
      complete: s.getBool(1),
      liveWatch: s.getBool(2),
      feedOff: s.getBool(3),
    };
  },
};

/**
 * Wire codec for `PluginDescribe` (2 data words, 12 pointers).
 *
 * @internal
 */
export const PluginDescribeCodec: StructCodec<T.PluginDescribe> = {
  dataWords: 2,
  pointerCount: 12,
  write(s, v, caps) {
    s.setUint32(0, v.apiVersion ?? 0);
    s.setText(0, v.id ?? "");
    s.setText(1, v.displayName ?? "");
    s.setTextList(2, v.rpcFeatures ?? []);
    if (v.scalarLimits != null) {
      ScalarLimitsCodec.write(s.initStruct(3, 2, 0), v.scalarLimits, caps);
    }
    if (v.capabilities != null) {
      PluginCapabilitiesCodec.write(s.initStruct(4, 1, 9), v.capabilities, caps);
    }
    s.setUint16(2, ord(A.PORTAL_AUTH_MODES, v.portalAuthMode ?? A.PORTAL_AUTH_MODES[0]!, "PortalAuthMode"));
    if (v.passwordEnvVar !== undefined) {
      s.setText(5, v.passwordEnvVar ?? "");
    }
    s.setTextList(6, v.aliases ?? []);
    s.setUint32(2, v.sortKey ?? 0);
    if (v.brand != null) {
      BrandCodec.write(s.initStruct(7, 0, 6), v.brand, caps);
    }
    {
      const list = v.configOptions ?? [];
      const items = s.initStructList(8, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        ConfigOptionCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cli != null) {
      CliSchemaCodec.write(s.initStruct(9, 0, 1), v.cli, caps);
    }
    if (v.catalog != null) {
      CatalogCapabilitiesCodec.write(s.initStruct(10, 1, 3), v.catalog, caps);
    }
    if (v.media != null) {
      MediaSupportCodec.write(s.initStruct(11, 0, 3), v.media, caps);
    }
  },
  read(s, caps) {
    const out: T.PluginDescribe = {
      apiVersion: s.getUint32(0),
      id: s.getText(0),
      displayName: s.getText(1),
      rpcFeatures: s.getTextList(2),
      scalarLimits: ScalarLimitsCodec.read(s.getStruct(3, 2, 0), caps),
      capabilities: PluginCapabilitiesCodec.read(s.getStruct(4, 1, 9), caps),
      portalAuthMode: fromOrd(A.PORTAL_AUTH_MODES, s.getUint16(2), "PortalAuthMode"),
      aliases: s.getTextList(6),
      sortKey: s.getUint32(2),
      brand: BrandCodec.read(s.getStruct(7, 0, 6), caps),
      configOptions: s.getStructList(8, 0, 3).map((item) => ConfigOptionCodec.read(item, caps)),
      cli: CliSchemaCodec.read(s.getStruct(9, 0, 1), caps),
      catalog: CatalogCapabilitiesCodec.read(s.getStruct(10, 1, 3), caps),
      media: MediaSupportCodec.read(s.getStruct(11, 0, 3), caps),
    };
    const passwordEnvVarValue = s.getText(5);
    if (!(passwordEnvVarValue === "")) {
      out.passwordEnvVar = passwordEnvVarValue;
    }
    return out;
  },
};

/**
 * Wire codec for `OidcClientTemplate` (1 data words, 5 pointers).
 *
 * @internal
 */
export const OidcClientTemplateCodec: StructCodec<T.OidcClientTemplate> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.clientId ?? "");
    s.setText(1, v.displayName ?? "");
    s.setText(2, v.callbackPath ?? "");
    s.setBool(0, v.publicClient ?? false);
    s.setTextList(3, v.defaultScopes ?? []);
    s.setBool(1, v.issueRefreshToken ?? false);
    s.setText(4, v.originConfigKey ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      clientId: s.getText(0),
      displayName: s.getText(1),
      callbackPath: s.getText(2),
      publicClient: s.getBool(0),
      defaultScopes: s.getTextList(3),
      issueRefreshToken: s.getBool(1),
      originConfigKey: s.getText(4),
    };
  },
};

/**
 * Wire codec for `OidcClientsOk` (0 data words, 1 pointers).
 *
 * @internal
 */
export const OidcClientsOkCodec: StructCodec<T.OidcClientsOk> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.clients ?? [];
      const items = s.initStructList(0, list.length, 1, 5);
      for (let i = 0; i < items.length; i++) {
        OidcClientTemplateCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      clients: s.getStructList(0, 1, 5).map((item) => OidcClientTemplateCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `OidcClientsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const OidcClientsReplyCodec: StructCodec<T.OidcClientsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          OidcClientsOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OidcClientsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: OidcClientsOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("OidcClientsReply", disc);
    }
  },
};

/**
 * Wire codec for `ExtensibleConfig` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ExtensibleConfigCodec: StructCodec<T.ExtensibleConfig> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.schemaVersion ?? 0);
    s.setText(0, v.mediaType ?? "");
    s.setData(1, v.payload ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      schemaVersion: s.getUint32(0),
      mediaType: s.getText(0),
      payload: s.getData(1),
    };
  },
};

/**
 * Wire codec for `Bindings` (0 data words, 24 pointers).
 *
 * @internal
 */
export const BindingsCodec: StructCodec<T.Bindings> = {
  dataWords: 0,
  pointerCount: 24,
  write(s, v, caps) {
    if (v.config != null) {
      ExtensibleConfigCodec.write(s.initStruct(0, 1, 2), v.config, caps);
    }
    if (v.secrets != null) {
      ExtensibleConfigCodec.write(s.initStruct(1, 1, 2), v.secrets, caps);
    }
    if (v.adapter != null) {
      DatabaseAdapterConfigCodec.write(s.initStruct(2, 1, 4), v.adapter, caps);
    }
    if (v.events != null) {
      s.setCap(3, caps.exportCap(v.events));
    }
    {
      const list = v.databases ?? [];
      const items = s.initStructList(4, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        NamedDatabaseCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cancel != null) {
      s.setCap(5, caps.exportCap(v.cancel));
    }
    if (v.storage != null) {
      s.setCap(6, caps.exportCap(v.storage));
    }
    {
      const list = v.queues ?? [];
      const items = s.initStructList(7, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        NamedQueueCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.kv ?? [];
      const items = s.initStructList(8, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        NamedKvCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.sockets != null) {
      s.setCap(9, caps.exportCap(v.sockets));
    }
    if (v.notify != null) {
      s.setCap(10, caps.exportCap(v.notify));
    }
    if (v.network != null) {
      NetworkGrantCodec.write(s.initStruct(11, 1, 3), v.network, caps);
    }
    if (v.origin != null) {
      s.setCap(12, caps.exportCap(v.origin));
    }
    if (v.ai != null) {
      s.setCap(13, caps.exportCap(v.ai));
    }
    if (v.webhooks != null) {
      s.setCap(14, caps.exportCap(v.webhooks));
    }
    {
      const list = v.hostEnv ?? [];
      const items = s.initStructList(15, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        HostValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.hostFiles ?? [];
      const items = s.initStructList(16, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        HostValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.buckets ?? [];
      const items = s.initStructList(17, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        NamedBucketCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.metricsDatasets ?? [];
      const items = s.initStructList(18, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        NamedMetricsDatasetCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(19, v.scopes ?? []);
    if (v.activity != null) {
      s.setCap(20, caps.exportCap(v.activity));
    }
    if (v.patrons != null) {
      s.setCap(21, caps.exportCap(v.patrons));
    }
    if (v.library != null) {
      s.setCap(22, caps.exportCap(v.library));
    }
    if (v.discover != null) {
      s.setCap(23, caps.exportCap(v.discover));
    }
  },
  read(s, caps) {
    const out: T.Bindings = {
      config: ExtensibleConfigCodec.read(s.getStruct(0, 1, 2), caps),
      secrets: ExtensibleConfigCodec.read(s.getStruct(1, 1, 2), caps),
      adapter: DatabaseAdapterConfigCodec.read(s.getStruct(2, 1, 4), caps),
      databases: s.getStructList(4, 0, 2).map((item) => NamedDatabaseCodec.read(item, caps)),
      queues: s.getStructList(7, 0, 3).map((item) => NamedQueueCodec.read(item, caps)),
      kv: s.getStructList(8, 0, 3).map((item) => NamedKvCodec.read(item, caps)),
      network: NetworkGrantCodec.read(s.getStruct(11, 1, 3), caps),
      hostEnv: s.getStructList(15, 0, 2).map((item) => HostValueCodec.read(item, caps)),
      hostFiles: s.getStructList(16, 0, 2).map((item) => HostValueCodec.read(item, caps)),
      buckets: s.getStructList(17, 0, 2).map((item) => NamedBucketCodec.read(item, caps)),
      metricsDatasets: s.getStructList(18, 0, 2).map((item) => NamedMetricsDatasetCodec.read(item, caps)),
      scopes: s.getTextList(19),
    };
    const eventsValue = caps.importCap(s.getCapIndex(3)) as T.EventPublisher;
    if (!(eventsValue == null)) {
      out.events = eventsValue;
    }
    const cancelValue = caps.importCap(s.getCapIndex(5)) as T.Cancellation;
    if (!(cancelValue == null)) {
      out.cancel = cancelValue;
    }
    const storageValue = caps.importCap(s.getCapIndex(6)) as T.Destination;
    if (!(storageValue == null)) {
      out.storage = storageValue;
    }
    const socketsValue = caps.importCap(s.getCapIndex(9)) as T.Sockets;
    if (!(socketsValue == null)) {
      out.sockets = socketsValue;
    }
    const notifyValue = caps.importCap(s.getCapIndex(10)) as T.NotificationRaiser;
    if (!(notifyValue == null)) {
      out.notify = notifyValue;
    }
    const originValue = caps.importCap(s.getCapIndex(12)) as T.Origin;
    if (!(originValue == null)) {
      out.origin = originValue;
    }
    const aiValue = caps.importCap(s.getCapIndex(13)) as T.AiRunner;
    if (!(aiValue == null)) {
      out.ai = aiValue;
    }
    const webhooksValue = caps.importCap(s.getCapIndex(14)) as T.Webhooks;
    if (!(webhooksValue == null)) {
      out.webhooks = webhooksValue;
    }
    const activityValue = caps.importCap(s.getCapIndex(20)) as T.Activity;
    if (!(activityValue == null)) {
      out.activity = activityValue;
    }
    const patronsValue = caps.importCap(s.getCapIndex(21)) as T.Patrons;
    if (!(patronsValue == null)) {
      out.patrons = patronsValue;
    }
    const libraryValue = caps.importCap(s.getCapIndex(22)) as T.Library;
    if (!(libraryValue == null)) {
      out.library = libraryValue;
    }
    const discoverValue = caps.importCap(s.getCapIndex(23)) as T.Discover;
    if (!(discoverValue == null)) {
      out.discover = discoverValue;
    }
    return out;
  },
};

/**
 * Wire codec for `HostValue` (0 data words, 2 pointers).
 *
 * @internal
 */
export const HostValueCodec: StructCodec<T.HostValue> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `NetworkGrant` (1 data words, 3 pointers).
 *
 * @internal
 */
export const NetworkGrantCodec: StructCodec<T.NetworkGrant> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setBool(0, v.outbound ?? false);
    s.setTextList(0, v.domains ?? []);
    s.setTextList(1, v.tcp ?? []);
    {
      const list = v.settings ?? [];
      const items = s.initStructList(2, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        SettingNetworkGrantCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      outbound: s.getBool(0),
      domains: s.getTextList(0),
      tcp: s.getTextList(1),
      settings: s.getStructList(2, 1, 3).map((item) => SettingNetworkGrantCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SettingNetworkGrant` (1 data words, 3 pointers).
 *
 * @internal
 */
export const SettingNetworkGrantCodec: StructCodec<T.SettingNetworkGrant> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint16(0, ord(A.SETTING_NETWORK_KINDS, v.network ?? A.SETTING_NETWORK_KINDS[0]!, "SettingNetworkKind"));
    if (v.destination !== undefined) {
      s.setText(1, v.destination ?? "");
    }
    s.setUint16(1, ord(A.SETTING_GRANT_STATES, v.state ?? A.SETTING_GRANT_STATES[0]!, "SettingGrantState"));
    if (v.error !== undefined) {
      s.setText(2, v.error ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.SettingNetworkGrant = {
      key: s.getText(0),
      network: fromOrd(A.SETTING_NETWORK_KINDS, s.getUint16(0), "SettingNetworkKind"),
      state: fromOrd(A.SETTING_GRANT_STATES, s.getUint16(1), "SettingGrantState"),
    };
    const destinationValue = s.getText(1);
    if (!(destinationValue === "")) {
      out.destination = destinationValue;
    }
    const errorValue = s.getText(2);
    if (!(errorValue === "")) {
      out.error = errorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `Entrypoints` (0 data words, 20 pointers).
 *
 * @internal
 */
export const EntrypointsCodec: StructCodec<T.Entrypoints> = {
  dataWords: 0,
  pointerCount: 20,
  write(s, v, caps) {
    if (v.eventConsumer != null) {
      s.setCap(0, caps.exportCap(v.eventConsumer));
    }
    if (v.jobRunner != null) {
      s.setCap(1, caps.exportCap(v.jobRunner));
    }
    if (v.storefront != null) {
      s.setCap(2, caps.exportCap(v.storefront));
    }
    if (v.storage != null) {
      s.setCap(3, caps.exportCap(v.storage));
    }
    if (v.databaseAdapter != null) {
      s.setCap(4, caps.exportCap(v.databaseAdapter));
    }
    if (v.remoteLibrary != null) {
      s.setCap(5, caps.exportCap(v.remoteLibrary));
    }
    if (v.cli != null) {
      s.setCap(6, caps.exportCap(v.cli));
    }
    if (v.oidc != null) {
      s.setCap(7, caps.exportCap(v.oidc));
    }
    if (v.queueConsumer != null) {
      s.setCap(8, caps.exportCap(v.queueConsumer));
    }
    if (v.scheduledHandler != null) {
      s.setCap(9, caps.exportCap(v.scheduledHandler));
    }
    if (v.metadata != null) {
      s.setCap(10, caps.exportCap(v.metadata));
    }
    if (v.mediaDownload != null) {
      s.setCap(11, caps.exportCap(v.mediaDownload));
    }
    if (v.socketHandler != null) {
      s.setCap(12, caps.exportCap(v.socketHandler));
    }
    if (v.metadataFiles != null) {
      s.setCap(13, caps.exportCap(v.metadataFiles));
    }
    if (v.notifier != null) {
      s.setCap(14, caps.exportCap(v.notifier));
    }
    if (v.ingress != null) {
      s.setCap(15, caps.exportCap(v.ingress));
    }
    if (v.ai != null) {
      s.setCap(16, caps.exportCap(v.ai));
    }
    if (v.webhookHandler != null) {
      s.setCap(17, caps.exportCap(v.webhookHandler));
    }
    if (v.provisioning != null) {
      s.setCap(18, caps.exportCap(v.provisioning));
    }
    if (v.observabilityDestination != null) {
      s.setCap(19, caps.exportCap(v.observabilityDestination));
    }
  },
  read(s, caps) {
    const out: T.Entrypoints = {
    };
    const eventConsumerValue = caps.importCap(s.getCapIndex(0)) as T.EventConsumer;
    if (!(eventConsumerValue == null)) {
      out.eventConsumer = eventConsumerValue;
    }
    const jobRunnerValue = caps.importCap(s.getCapIndex(1)) as T.JobRunner;
    if (!(jobRunnerValue == null)) {
      out.jobRunner = jobRunnerValue;
    }
    const storefrontValue = caps.importCap(s.getCapIndex(2)) as T.ContentSource;
    if (!(storefrontValue == null)) {
      out.storefront = storefrontValue;
    }
    const storageValue = caps.importCap(s.getCapIndex(3)) as T.Destination;
    if (!(storageValue == null)) {
      out.storage = storageValue;
    }
    const databaseAdapterValue = caps.importCap(s.getCapIndex(4)) as T.Database;
    if (!(databaseAdapterValue == null)) {
      out.databaseAdapter = databaseAdapterValue;
    }
    const remoteLibraryValue = caps.importCap(s.getCapIndex(5)) as T.RemoteLibrary;
    if (!(remoteLibraryValue == null)) {
      out.remoteLibrary = remoteLibraryValue;
    }
    const cliValue = caps.importCap(s.getCapIndex(6)) as T.PluginCli;
    if (!(cliValue == null)) {
      out.cli = cliValue;
    }
    const oidcValue = caps.importCap(s.getCapIndex(7)) as T.Oidc;
    if (!(oidcValue == null)) {
      out.oidc = oidcValue;
    }
    const queueConsumerValue = caps.importCap(s.getCapIndex(8)) as T.QueueConsumer;
    if (!(queueConsumerValue == null)) {
      out.queueConsumer = queueConsumerValue;
    }
    const scheduledHandlerValue = caps.importCap(s.getCapIndex(9)) as T.ScheduledHandler;
    if (!(scheduledHandlerValue == null)) {
      out.scheduledHandler = scheduledHandlerValue;
    }
    const metadataValue = caps.importCap(s.getCapIndex(10)) as T.MetadataProvider;
    if (!(metadataValue == null)) {
      out.metadata = metadataValue;
    }
    const mediaDownloadValue = caps.importCap(s.getCapIndex(11)) as T.MediaDownloader;
    if (!(mediaDownloadValue == null)) {
      out.mediaDownload = mediaDownloadValue;
    }
    const socketHandlerValue = caps.importCap(s.getCapIndex(12)) as T.SocketHandler;
    if (!(socketHandlerValue == null)) {
      out.socketHandler = socketHandlerValue;
    }
    const metadataFilesValue = caps.importCap(s.getCapIndex(13)) as T.MetadataFiles;
    if (!(metadataFilesValue == null)) {
      out.metadataFiles = metadataFilesValue;
    }
    const notifierValue = caps.importCap(s.getCapIndex(14)) as T.Notifier;
    if (!(notifierValue == null)) {
      out.notifier = notifierValue;
    }
    const ingressValue = caps.importCap(s.getCapIndex(15)) as T.Ingress;
    if (!(ingressValue == null)) {
      out.ingress = ingressValue;
    }
    const aiValue = caps.importCap(s.getCapIndex(16)) as T.AiModels;
    if (!(aiValue == null)) {
      out.ai = aiValue;
    }
    const webhookHandlerValue = caps.importCap(s.getCapIndex(17)) as T.WebhookHandler;
    if (!(webhookHandlerValue == null)) {
      out.webhookHandler = webhookHandlerValue;
    }
    const provisioningValue = caps.importCap(s.getCapIndex(18)) as T.Provisioning;
    if (!(provisioningValue == null)) {
      out.provisioning = provisioningValue;
    }
    const observabilityDestinationValue = caps.importCap(s.getCapIndex(19)) as T.ObservabilityDestination;
    if (!(observabilityDestinationValue == null)) {
      out.observabilityDestination = observabilityDestinationValue;
    }
    return out;
  },
};

/**
 * Wire codec for `EntrypointsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EntrypointsReplyCodec: StructCodec<T.EntrypointsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          EntrypointsCodec.write(s.initStruct(0, 0, 20), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EntrypointsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: EntrypointsCodec.read(s.getStruct(0, 0, 20), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EntrypointsReply", disc);
    }
  },
};

/**
 * Wire codec for `JobInvocation` (3 data words, 8 pointers).
 *
 * @internal
 */
export const JobInvocationCodec: StructCodec<T.JobInvocation> = {
  dataWords: 3,
  pointerCount: 8,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.payloadSchemaVersion ?? 0);
    s.setText(0, v.invocationId ?? "");
    s.setText(1, v.commandType ?? "");
    s.setText(2, v.payloadJson ?? "");
    s.setText(3, v.idempotencyKey ?? "");
    s.setUint32(1, v.attempt ?? 0);
    s.setText(4, v.correlationId ?? "");
    s.setText(5, v.causationId ?? "");
    s.setUint64(1, BigInt(v.deadlineUnixMs ?? 0));
    s.setText(6, v.checkpointJson ?? "");
    s.setUint32(4, v.checkpointSchemaVersion ?? 0);
    s.setUint32(5, v.invocationSequence ?? 0);
    s.setText(7, v.stepId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      payloadSchemaVersion: s.getUint32(0),
      invocationId: s.getText(0),
      commandType: s.getText(1),
      payloadJson: s.getText(2),
      idempotencyKey: s.getText(3),
      attempt: s.getUint32(1),
      correlationId: s.getText(4),
      causationId: s.getText(5),
      deadlineUnixMs: Number(s.getUint64(1)),
      checkpointJson: s.getText(6),
      checkpointSchemaVersion: s.getUint32(4),
      invocationSequence: s.getUint32(5),
      stepId: s.getText(7),
    };
  },
};

/**
 * Wire codec for `CompletedOutcome` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CompletedOutcomeCodec: StructCodec<T.CompletedOutcome> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
    s.setUint64(0, BigInt(v.bytesCopied ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0),
      bytesCopied: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `RetryableOutcome` (1 data words, 1 pointers).
 *
 * @internal
 */
export const RetryableOutcomeCodec: StructCodec<T.RetryableOutcome> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
    s.setUint64(0, BigInt(v.retryAfterUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0),
      retryAfterUnixMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `RejectedOutcome` (0 data words, 1 pointers).
 *
 * @internal
 */
export const RejectedOutcomeCodec: StructCodec<T.RejectedOutcome> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0),
    };
  },
};

/**
 * Wire codec for `CancelledOutcome` (0 data words, 1 pointers).
 *
 * @internal
 */
export const CancelledOutcomeCodec: StructCodec<T.CancelledOutcome> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.message ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      message: s.getText(0),
    };
  },
};

/**
 * Wire codec for `SuspendedOutcome` (2 data words, 1 pointers).
 *
 * @internal
 */
export const SuspendedOutcomeCodec: StructCodec<T.SuspendedOutcome> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.checkpointJson ?? "");
    s.setUint32(0, v.checkpointSchemaVersion ?? 0);
    s.setUint64(1, BigInt(v.wakeAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      checkpointJson: s.getText(0),
      checkpointSchemaVersion: s.getUint32(0),
      wakeAtUnixMs: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `JobOutcome` (1 data words, 1 pointers).
 *
 * @internal
 */
export const JobOutcomeCodec: StructCodec<T.JobOutcome> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "completed":
        s.setUint16(0, 0);
        if (v.value != null) {
          CompletedOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "retryable":
        s.setUint16(0, 1);
        if (v.value != null) {
          RetryableOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "rejected":
        s.setUint16(0, 2);
        if (v.value != null) {
          RejectedOutcomeCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "cancelled":
        s.setUint16(0, 3);
        if (v.value != null) {
          CancelledOutcomeCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "suspended":
        s.setUint16(0, 4);
        if (v.value != null) {
          SuspendedOutcomeCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("JobOutcome", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "completed", value: CompletedOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "retryable", value: RetryableOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 2:
        return { kind: "rejected", value: RejectedOutcomeCodec.read(s.getStruct(0, 0, 1), caps) };
      case 3:
        return { kind: "cancelled", value: CancelledOutcomeCodec.read(s.getStruct(0, 0, 1), caps) };
      case 4:
        return { kind: "suspended", value: SuspendedOutcomeCodec.read(s.getStruct(0, 2, 1), caps) };
      default:
        throw unknownUnion("JobOutcome", disc);
    }
  },
};

/**
 * Wire codec for `DomainEvent` (4 data words, 9 pointers).
 *
 * @internal
 */
export const DomainEventCodec: StructCodec<T.DomainEvent> = {
  dataWords: 4,
  pointerCount: 9,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.eventId ?? "");
    s.setText(1, v.eventType ?? "");
    s.setUint32(0, v.schemaVersion ?? 0);
    s.setUint64(1, BigInt(v.occurredAtUnixMs ?? 0));
    s.setText(2, v.accountId ?? "");
    s.setText(3, v.correlationId ?? "");
    s.setText(4, v.causationId ?? "");
    s.setText(5, v.deduplicationKey ?? "");
    s.setUint32(1, v.deliveryAttempt ?? 0);
    s.setData(6, v.payload ?? EMPTY_BYTES);
    s.setText(7, v.checkpointJson ?? "");
    s.setUint32(4, v.checkpointSchemaVersion ?? 0);
    s.setUint32(5, v.invocationSequence ?? 0);
    s.setBool(192, v.resumePending ?? false);
    s.setText(8, v.source ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      eventId: s.getText(0),
      eventType: s.getText(1),
      schemaVersion: s.getUint32(0),
      occurredAtUnixMs: Number(s.getUint64(1)),
      accountId: s.getText(2),
      correlationId: s.getText(3),
      causationId: s.getText(4),
      deduplicationKey: s.getText(5),
      deliveryAttempt: s.getUint32(1),
      payload: s.getData(6),
      checkpointJson: s.getText(7),
      checkpointSchemaVersion: s.getUint32(4),
      invocationSequence: s.getUint32(5),
      resumePending: s.getBool(192),
      source: s.getText(8),
    };
  },
};

/**
 * Wire codec for `EventAck` (0 data words, 0 pointers).
 *
 * @internal
 */
export const EventAckCodec: StructCodec<T.EventAck> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    return {
      dummy: undefined,
    };
  },
};

/**
 * Wire codec for `EventRetry` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EventRetryCodec: StructCodec<T.EventRetry> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.retryAtUnixMs ?? 0));
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      retryAtUnixMs: Number(s.getUint64(0)),
      reason: s.getText(0),
    };
  },
};

/**
 * Wire codec for `EventReject` (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventRejectCodec: StructCodec<T.EventReject> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      reason: s.getText(0),
    };
  },
};

/**
 * Wire codec for `EventDeadLetter` (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventDeadLetterCodec: StructCodec<T.EventDeadLetter> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      reason: s.getText(0),
    };
  },
};

/**
 * Wire codec for `EventSuspended` (2 data words, 3 pointers).
 *
 * @internal
 */
export const EventSuspendedCodec: StructCodec<T.EventSuspended> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.checkpointJson ?? "");
    s.setUint32(0, v.checkpointSchemaVersion ?? 0);
    s.setUint64(1, BigInt(v.wakeAtUnixMs ?? 0));
    s.setText(1, v.wakeOnEventType ?? "");
    s.setText(2, v.wakeOnFilterJson ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      checkpointJson: s.getText(0),
      checkpointSchemaVersion: s.getUint32(0),
      wakeAtUnixMs: Number(s.getUint64(1)),
      wakeOnEventType: s.getText(1),
      wakeOnFilterJson: s.getText(2),
    };
  },
};

/**
 * Wire codec for `EventResult` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EventResultCodec: StructCodec<T.EventResult> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ack":
        s.setUint16(0, 0);
        if (v.value != null) {
          EventAckCodec.write(s.initStruct(0, 0, 0), v.value, caps);
        }
        break;
      case "retry":
        s.setUint16(0, 1);
        if (v.value != null) {
          EventRetryCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "reject":
        s.setUint16(0, 2);
        if (v.value != null) {
          EventRejectCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "deadLetter":
        s.setUint16(0, 3);
        if (v.value != null) {
          EventDeadLetterCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "suspended":
        s.setUint16(0, 4);
        if (v.value != null) {
          EventSuspendedCodec.write(s.initStruct(0, 2, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventResult", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ack", value: EventAckCodec.read(s.getStruct(0, 0, 0), caps) };
      case 1:
        return { kind: "retry", value: EventRetryCodec.read(s.getStruct(0, 1, 1), caps) };
      case 2:
        return { kind: "reject", value: EventRejectCodec.read(s.getStruct(0, 0, 1), caps) };
      case 3:
        return { kind: "deadLetter", value: EventDeadLetterCodec.read(s.getStruct(0, 0, 1), caps) };
      case 4:
        return { kind: "suspended", value: EventSuspendedCodec.read(s.getStruct(0, 2, 3), caps) };
      default:
        throw unknownUnion("EventResult", disc);
    }
  },
};

/**
 * Wire codec for `EventBatch` (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventBatchCodec: StructCodec<T.EventBatch> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.events ?? [];
      const items = s.initStructList(0, list.length, 4, 9);
      for (let i = 0; i < items.length; i++) {
        DomainEventCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      events: s.getStructList(0, 4, 9).map((item) => DomainEventCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `EventBatchReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EventBatchReplyCodec: StructCodec<T.EventBatchReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 1, 1);
          for (let i = 0; i < items.length; i++) {
            EventResultCodec.write(items[i]!, list[i]!, caps);
          }
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventBatchReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: s.getStructList(0, 1, 1).map((item) => EventResultCodec.read(item, caps)) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EventBatchReply", disc);
    }
  },
};

/**
 * Wire codec for `EventReadRequest` (2 data words, 2 pointers).
 *
 * @internal
 */
export const EventReadRequestCodec: StructCodec<T.EventReadRequest> = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.after ?? "");
    s.setUint64(0, BigInt(v.sinceUnixMs ?? 0));
    s.setTextList(1, v.types ?? []);
    s.setUint32(2, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      after: s.getText(0),
      sinceUnixMs: Number(s.getUint64(0)),
      types: s.getTextList(1),
      limit: s.getUint32(2),
    };
  },
};

/**
 * Wire codec for `EventReadPage` (1 data words, 3 pointers).
 *
 * @internal
 */
export const EventReadPageCodec: StructCodec<T.EventReadPage> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.events ?? [];
      const items = s.initStructList(0, list.length, 4, 9);
      for (let i = 0; i < items.length; i++) {
        DomainEventCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.cursor ?? "");
    s.setBool(0, v.more ?? false);
    s.setTextList(2, v.expiredEventIds ?? []);
    s.setBool(1, v.truncated ?? false);
  },
  read(s, caps) {
    return {
      events: s.getStructList(0, 4, 9).map((item) => DomainEventCodec.read(item, caps)),
      cursor: s.getText(1),
      more: s.getBool(0),
      expiredEventIds: s.getTextList(2),
      truncated: s.getBool(1),
    };
  },
};

/**
 * Wire codec for `EventReadReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EventReadReplyCodec: StructCodec<T.EventReadReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          EventReadPageCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventReadReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: EventReadPageCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EventReadReply", disc);
    }
  },
};

/**
 * Wire codec for `JobController` (0 data words, 5 pointers).
 *
 * @internal
 */
export const JobControllerCodec: StructCodec<T.JobController> = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    if (v.invocation != null) {
      JobInvocationCodec.write(s.initStruct(0, 3, 8), v.invocation, caps);
    }
    if (v.input != null) {
      s.setCap(1, caps.exportCap(v.input));
    }
    if (v.output != null) {
      s.setCap(2, caps.exportCap(v.output));
    }
    if (v.progress != null) {
      s.setCap(3, caps.exportCap(v.progress));
    }
    if (v.cancel != null) {
      s.setCap(4, caps.exportCap(v.cancel));
    }
  },
  read(s, caps) {
    const out: T.JobController = {
      invocation: JobInvocationCodec.read(s.getStruct(0, 3, 8), caps),
    };
    const inputValue = caps.importCap(s.getCapIndex(1)) as T.Source;
    if (!(inputValue == null)) {
      out.input = inputValue;
    }
    const outputValue = caps.importCap(s.getCapIndex(2)) as T.Destination;
    if (!(outputValue == null)) {
      out.output = outputValue;
    }
    const progressValue = caps.importCap(s.getCapIndex(3)) as T.ProgressSink;
    if (!(progressValue == null)) {
      out.progress = progressValue;
    }
    const cancelValue = caps.importCap(s.getCapIndex(4)) as T.Cancellation;
    if (!(cancelValue == null)) {
      out.cancel = cancelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `HeadOk` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HeadOkCodec: StructCodec<T.HeadOk> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.meta != null) {
      ObjectMetadataCodec.write(s.initStruct(0, 2, 6), v.meta, caps);
    }
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      meta: ObjectMetadataCodec.read(s.getStruct(0, 2, 6), caps),
    };
  },
};

/**
 * Wire codec for `HeadReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HeadReplyCodec: StructCodec<T.HeadReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HeadOkCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HeadReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HeadOkCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HeadReply", disc);
    }
  },
};

/**
 * Wire codec for `ListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ListReplyCodec: StructCodec<T.ListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ListPageCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ListPageCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ListReply", disc);
    }
  },
};

/**
 * Wire codec for `GetOk` (0 data words, 2 pointers).
 *
 * @internal
 */
export const GetOkCodec: StructCodec<T.GetOk> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.meta != null) {
      ObjectMetadataCodec.write(s.initStruct(0, 2, 6), v.meta, caps);
    }
    if (v.body != null) {
      s.setCap(1, caps.exportCap(v.body));
    }
  },
  read(s, caps) {
    const out: T.GetOk = {
      meta: ObjectMetadataCodec.read(s.getStruct(0, 2, 6), caps),
    };
    const bodyValue = caps.importCap(s.getCapIndex(1)) as T.ByteSource;
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    return out;
  },
};

/**
 * Wire codec for `GetReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const GetReplyCodec: StructCodec<T.GetReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          GetOkCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("GetReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: GetOkCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("GetReply", disc);
    }
  },
};

/**
 * Wire codec for `PutReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PutReplyCodec: StructCodec<T.PutReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PutResultCodec.write(s.initStruct(0, 3, 5), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PutReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PutResultCodec.read(s.getStruct(0, 3, 5), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PutReply", disc);
    }
  },
};

/**
 * Wire codec for `CopyReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CopyReplyCodec: StructCodec<T.CopyReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CopyResultCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CopyReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CopyResultCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CopyReply", disc);
    }
  },
};

/**
 * Wire codec for `MoveReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MoveReplyCodec: StructCodec<T.MoveReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MoveResultCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MoveReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MoveResultCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MoveReply", disc);
    }
  },
};

/**
 * Wire codec for `MoveManyReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MoveManyReplyCodec: StructCodec<T.MoveManyReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MoveManyPageCodec.write(s.initStruct(0, 2, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MoveManyReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MoveManyPageCodec.read(s.getStruct(0, 2, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MoveManyReply", disc);
    }
  },
};

/**
 * Wire codec for `DeleteManyReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DeleteManyReplyCodec: StructCodec<T.DeleteManyReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DeleteManyResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DeleteManyReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DeleteManyResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DeleteManyReply", disc);
    }
  },
};

/**
 * Wire codec for `HeadManyReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HeadManyReplyCodec: StructCodec<T.HeadManyReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HeadManyResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HeadManyReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HeadManyResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HeadManyReply", disc);
    }
  },
};

/**
 * Wire codec for `TranslateKeysReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const TranslateKeysReplyCodec: StructCodec<T.TranslateKeysReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          TranslateKeysResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("TranslateKeysReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: TranslateKeysResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("TranslateKeysReply", disc);
    }
  },
};

/**
 * Wire codec for `ChangesReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ChangesReplyCodec: StructCodec<T.ChangesReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ChangesPageCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ChangesReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ChangesPageCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ChangesReply", disc);
    }
  },
};

/**
 * Wire codec for `EmptyReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EmptyReplyCodec: StructCodec<T.EmptyReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EmptyReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok" };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EmptyReply", disc);
    }
  },
};

/**
 * Wire codec for `PullOk` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PullOkCodec: StructCodec<T.PullOk> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.chunk ?? EMPTY_BYTES);
    s.setBool(0, v.done ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      chunk: s.getData(0),
      done: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `PullReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PullReplyCodec: StructCodec<T.PullReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PullOkCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PullReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PullOkCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PullReply", disc);
    }
  },
};

/**
 * Wire codec for `OpenOk` (0 data words, 2 pointers).
 *
 * @internal
 */
export const OpenOkCodec: StructCodec<T.OpenOk> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.meta != null) {
      ObjectMetadataCodec.write(s.initStruct(0, 2, 6), v.meta, caps);
    }
    if (v.body != null) {
      s.setCap(1, caps.exportCap(v.body));
    }
  },
  read(s, caps) {
    const out: T.OpenOk = {
      meta: ObjectMetadataCodec.read(s.getStruct(0, 2, 6), caps),
    };
    const bodyValue = caps.importCap(s.getCapIndex(1)) as T.ByteSource;
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    return out;
  },
};

/**
 * Wire codec for `OpenReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const OpenReplyCodec: StructCodec<T.OpenReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          OpenOkCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OpenReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: OpenOkCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("OpenReply", disc);
    }
  },
};

/**
 * Wire codec for `DescribeReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DescribeReplyCodec: StructCodec<T.DescribeReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PluginDescribeCodec.write(s.initStruct(0, 2, 12), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DescribeReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PluginDescribeCodec.read(s.getStruct(0, 2, 12), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DescribeReply", disc);
    }
  },
};

/**
 * Wire codec for `HandleReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HandleReplyCodec: StructCodec<T.HandleReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          JobOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HandleReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: JobOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HandleReply", disc);
    }
  },
};

/**
 * Wire codec for `HealthOk` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HealthOkCodec: StructCodec<T.HealthOk> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.ok ?? false);
    s.setText(0, v.detail ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      ok: s.getBool(0),
      detail: s.getText(0),
    };
  },
};

/**
 * Wire codec for `HealthReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HealthReplyCodec: StructCodec<T.HealthReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HealthOkCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HealthReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HealthOkCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HealthReply", disc);
    }
  },
};

/**
 * Wire codec for `AdapterSessionReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterSessionReplyCodec: StructCodec<T.AdapterSessionReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          s.setCap(0, caps.exportCap(v.value));
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("AdapterSessionReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: caps.importCap(s.getCapIndex(0)) as T.AdapterDatabaseSession };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("AdapterSessionReply", disc);
    }
  },
};

/**
 * Wire codec for `GuestDatabaseReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseReplyCodec: StructCodec<T.GuestDatabaseReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          s.setCap(0, caps.exportCap(v.value));
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("GuestDatabaseReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: caps.importCap(s.getCapIndex(0)) as T.GuestDatabase };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("GuestDatabaseReply", disc);
    }
  },
};

/**
 * Wire codec for `OriginResponse` (1 data words, 2 pointers).
 *
 * @internal
 */
export const OriginResponseCodec: StructCodec<T.OriginResponse> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setUint16(0, v.status ?? 0);
    {
      const list = v.headers ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.body != null) {
      s.setCap(1, caps.exportCap(v.body));
    }
  },
  read(s, caps) {
    const out: T.OriginResponse = {
      status: s.getUint16(0),
      headers: s.getStructList(0, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
    };
    const bodyValue = caps.importCap(s.getCapIndex(1)) as T.ByteSource;
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    return out;
  },
};

/**
 * Wire codec for `OriginFetchReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const OriginFetchReplyCodec: StructCodec<T.OriginFetchReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          OriginResponseCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OriginFetchReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: OriginResponseCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("OriginFetchReply", disc);
    }
  },
};

/**
 * Wire codec for `NamedDatabase` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NamedDatabaseCodec: StructCodec<T.NamedDatabase> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    if (v.database != null) {
      s.setCap(1, caps.exportCap(v.database));
    }
  },
  read(s, caps) {
    const out: T.NamedDatabase = {
      name: s.getText(0),
    };
    const databaseValue = caps.importCap(s.getCapIndex(1)) as T.GuestDatabase;
    if (!(databaseValue == null)) {
      out.database = databaseValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NamedQueue` (0 data words, 3 pointers).
 *
 * @internal
 */
export const NamedQueueCodec: StructCodec<T.NamedQueue> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setText(1, v.queue ?? "");
    if (v.producer != null) {
      s.setCap(2, caps.exportCap(v.producer));
    }
  },
  read(s, caps) {
    const out: T.NamedQueue = {
      name: s.getText(0),
      queue: s.getText(1),
    };
    const producerValue = caps.importCap(s.getCapIndex(2)) as T.QueueProducer;
    if (!(producerValue == null)) {
      out.producer = producerValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NamedBucket` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NamedBucketCodec: StructCodec<T.NamedBucket> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    if (v.bucket != null) {
      s.setCap(1, caps.exportCap(v.bucket));
    }
  },
  read(s, caps) {
    const out: T.NamedBucket = {
      name: s.getText(0),
    };
    const bucketValue = caps.importCap(s.getCapIndex(1)) as T.Destination;
    if (!(bucketValue == null)) {
      out.bucket = bucketValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NamedMetricsDataset` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NamedMetricsDatasetCodec: StructCodec<T.NamedMetricsDataset> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    if (v.dataset != null) {
      s.setCap(1, caps.exportCap(v.dataset));
    }
  },
  read(s, caps) {
    const out: T.NamedMetricsDataset = {
      name: s.getText(0),
    };
    const datasetValue = caps.importCap(s.getCapIndex(1)) as T.MetricsDataset;
    if (!(datasetValue == null)) {
      out.dataset = datasetValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NamedKv` (0 data words, 3 pointers).
 *
 * @internal
 */
export const NamedKvCodec: StructCodec<T.NamedKv> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setText(1, v.namespace ?? "");
    if (v.kv != null) {
      s.setCap(2, caps.exportCap(v.kv));
    }
  },
  read(s, caps) {
    const out: T.NamedKv = {
      name: s.getText(0),
      namespace: s.getText(1),
    };
    const kvValue = caps.importCap(s.getCapIndex(2)) as T.KvNamespace;
    if (!(kvValue == null)) {
      out.kv = kvValue;
    }
    return out;
  },
};

/**
 * Wire codec for `EventConsumerSpec` (1 data words, 2 pointers).
 *
 * @internal
 */
export const EventConsumerSpecCodec: StructCodec<T.EventConsumerSpec> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.eventType ?? "");
    s.setUint32List(1, v.schemaVersions ?? []);
    s.setBool(0, v.supportsSuspend ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      eventType: s.getText(0),
      schemaVersions: s.getUint32List(1),
      supportsSuspend: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `PluginCapabilities` (1 data words, 9 pointers).
 *
 * @internal
 */
export const PluginCapabilitiesCodec: StructCodec<T.PluginCapabilities> = {
  dataWords: 1,
  pointerCount: 9,
  write(s, v, caps) {
    s.setUint16List(0, (v.entrypoints ?? []).map((v) => ord(A.ENTRYPOINTS, v, "Entrypoint")));
    {
      const list = v.consumes ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        EventConsumerSpecCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(2, v.produces ?? []);
    s.setTextList(3, v.jobs ?? []);
    s.setTextList(4, v.databases ?? []);
    s.setTextList(5, v.bindings ?? []);
    s.setTextList(6, v.queueConsumers ?? []);
    s.setTextList(7, v.queueProducers ?? []);
    s.setTextList(8, v.crons ?? []);
    s.setBool(0, v.sockets ?? false);
    s.setBool(1, v.webhooks ?? false);
  },
  read(s, caps) {
    return {
      entrypoints: s.getUint16List(0).map((v) => fromOrd(A.ENTRYPOINTS, v, "Entrypoint")),
      consumes: s.getStructList(1, 1, 2).map((item) => EventConsumerSpecCodec.read(item, caps)),
      produces: s.getTextList(2),
      jobs: s.getTextList(3),
      databases: s.getTextList(4),
      bindings: s.getTextList(5),
      queueConsumers: s.getTextList(6),
      queueProducers: s.getTextList(7),
      crons: s.getTextList(8),
      sockets: s.getBool(0),
      webhooks: s.getBool(1),
    };
  },
};

/**
 * Wire codec for `CatalogCapabilities` (1 data words, 3 pointers).
 *
 * @internal
 */
export const CatalogCapabilitiesCodec: StructCodec<T.CatalogCapabilities> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setBool(0, v.detailByIsbn ?? false);
    s.setBool(1, v.priceByIsbn ?? false);
    s.setBool(2, v.priceByAsin ?? false);
    s.setBool(3, v.detailByProductId ?? false);
    s.setBool(4, v.qualityOffers ?? false);
    s.setBool(5, v.seriesListing ?? false);
    s.setBool(6, v.contributorListing ?? false);
    s.setBool(7, v.relatedListing ?? false);
    s.setBool(8, v.feeds ?? false);
    if (v.personalReads != null) {
      PersonalFieldsCodec.write(s.initStruct(0, 1, 0), v.personalReads, caps);
    }
    if (v.personalWrites != null) {
      PersonalFieldsCodec.write(s.initStruct(1, 1, 0), v.personalWrites, caps);
    }
    s.setUint16(1, ord(A.PERSONAL_MATCHS, v.personalMatch ?? A.PERSONAL_MATCHS[0]!, "PersonalMatch"));
    if (v.ratingScale != null) {
      RatingScaleCodec.write(s.initStruct(2, 1, 0), v.ratingScale, caps);
    }
    s.setBool(9, v.wantedTitles ?? false);
    s.setBool(10, v.openTitles ?? false);
    s.setBool(11, v.storeRecords ?? false);
  },
  read(s, caps) {
    return {
      detailByIsbn: s.getBool(0),
      priceByIsbn: s.getBool(1),
      priceByAsin: s.getBool(2),
      detailByProductId: s.getBool(3),
      qualityOffers: s.getBool(4),
      seriesListing: s.getBool(5),
      contributorListing: s.getBool(6),
      relatedListing: s.getBool(7),
      feeds: s.getBool(8),
      personalReads: PersonalFieldsCodec.read(s.getStruct(0, 1, 0), caps),
      personalWrites: PersonalFieldsCodec.read(s.getStruct(1, 1, 0), caps),
      personalMatch: fromOrd(A.PERSONAL_MATCHS, s.getUint16(1), "PersonalMatch"),
      ratingScale: RatingScaleCodec.read(s.getStruct(2, 1, 0), caps),
      wantedTitles: s.getBool(9),
      openTitles: s.getBool(10),
      storeRecords: s.getBool(11),
    };
  },
};

/**
 * Wire codec for `RatingScale` (1 data words, 0 pointers).
 *
 * @internal
 */
export const RatingScaleCodec: StructCodec<T.RatingScale> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.RATING_SCALE_KINDS, v.kind ?? A.RATING_SCALE_KINDS[0]!, "RatingScaleKind"));
    s.setUint32(1, v.steps ?? 0);
    s.setBool(16, v.dimensions ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(A.RATING_SCALE_KINDS, s.getUint16(0), "RatingScaleKind"),
      steps: s.getUint32(1),
      dimensions: s.getBool(16),
    };
  },
};

/**
 * Wire codec for `PersonalTitleRef` (0 data words, 3 pointers).
 *
 * @internal
 */
export const PersonalTitleRefCodec: StructCodec<T.PersonalTitleRef> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.productId ?? "");
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(2, v.storeRef ?? "");
  },
  read(s, caps) {
    return {
      productId: s.getText(0),
      identifiers: s.getStructList(1, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      storeRef: s.getText(2),
    };
  },
};

/**
 * Wire codec for `Brand` (0 data words, 6 pointers).
 *
 * @internal
 */
export const BrandCodec: StructCodec<T.Brand> = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setText(1, v.name ?? "");
    s.setText(2, v.bg ?? "");
    s.setText(3, v.fg ?? "");
    s.setText(4, v.accent ?? "");
    if (v.iconUrl !== undefined) {
      s.setText(5, v.iconUrl ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.Brand = {
      id: s.getText(0),
      name: s.getText(1),
      bg: s.getText(2),
      fg: s.getText(3),
      accent: s.getText(4),
    };
    const iconUrlValue = s.getText(5);
    if (!(iconUrlValue === "")) {
      out.iconUrl = iconUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ConfigOption` (0 data words, 3 pointers).
 *
 * @internal
 */
export const ConfigOptionCodec: StructCodec<T.ConfigOption> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    s.setText(1, v.label ?? "");
    {
      const list = v.values ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ConfigOptionValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      label: s.getText(1),
      values: s.getStructList(2, 0, 2).map((item) => ConfigOptionValueCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `ConfigOptionValue` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ConfigOptionValueCodec: StructCodec<T.ConfigOptionValue> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setText(1, v.label ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
      label: s.getText(1),
    };
  },
};

/**
 * Wire codec for `CliSchema` (0 data words, 1 pointers).
 *
 * @internal
 */
export const CliSchemaCodec: StructCodec<T.CliSchema> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.commands ?? [];
      const items = s.initStructList(0, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        CliCommandSpecCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      commands: s.getStructList(0, 0, 3).map((item) => CliCommandSpecCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `CliCommandSpec` (0 data words, 3 pointers).
 *
 * @internal
 */
export const CliCommandSpecCodec: StructCodec<T.CliCommandSpec> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    if (v.about !== undefined) {
      s.setText(1, v.about ?? "");
    }
    {
      const list = v.args ?? [];
      const items = s.initStructList(2, list.length, 1, 5);
      for (let i = 0; i < items.length; i++) {
        CliArgSpecCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.CliCommandSpec = {
      name: s.getText(0),
      args: s.getStructList(2, 1, 5).map((item) => CliArgSpecCodec.read(item, caps)),
    };
    const aboutValue = s.getText(1);
    if (!(aboutValue === "")) {
      out.about = aboutValue;
    }
    return out;
  },
};

/**
 * Wire codec for `CliArgSpec` (1 data words, 5 pointers).
 *
 * @internal
 */
export const CliArgSpecCodec: StructCodec<T.CliArgSpec> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    if (v.long !== undefined) {
      s.setText(1, v.long ?? "");
    }
    if (v.short !== undefined) {
      s.setText(2, v.short ?? "");
    }
    s.setUint16(0, ord(A.CLI_ARG_KINDS, v.kind ?? A.CLI_ARG_KINDS[0]!, "CliArgKind"));
    s.setBool(16, v.required ?? false);
    if (v.default !== undefined) {
      s.setText(3, v.default ?? "");
    }
    if (v.about !== undefined) {
      s.setText(4, v.about ?? "");
    }
    s.setBool(17, v.positional ?? false);
  },
  read(s, caps) {
    void caps;
    const out: T.CliArgSpec = {
      name: s.getText(0),
      kind: fromOrd(A.CLI_ARG_KINDS, s.getUint16(0), "CliArgKind"),
      required: s.getBool(16),
      positional: s.getBool(17),
    };
    const longValue = s.getText(1);
    if (!(longValue === "")) {
      out.long = longValue;
    }
    const shortValue = s.getText(2);
    if (!(shortValue === "")) {
      out.short = shortValue;
    }
    const defaultValue = s.getText(3);
    if (!(defaultValue === "")) {
      out.default = defaultValue;
    }
    const aboutValue = s.getText(4);
    if (!(aboutValue === "")) {
      out.about = aboutValue;
    }
    return out;
  },
};

/**
 * Wire codec for `CliArg` (0 data words, 2 pointers).
 *
 * @internal
 */
export const CliArgCodec: StructCodec<T.CliArg> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `CliInvokeParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const CliInvokeParamsCodec: StructCodec<T.CliInvokeParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.command ?? "");
    {
      const list = v.args ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        CliArgCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      command: s.getText(0),
      args: s.getStructList(1, 0, 2).map((item) => CliArgCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `CliInvokeResult` (1 data words, 3 pointers).
 *
 * @internal
 */
export const CliInvokeResultCodec: StructCodec<T.CliInvokeResult> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setInt32(0, v.exitCode ?? 0);
    s.setText(0, v.stdout ?? "");
    s.setText(1, v.stderr ?? "");
    if (v.payload != null) {
      ExtensibleConfigCodec.write(s.initStruct(2, 1, 2), v.payload, caps);
    }
  },
  read(s, caps) {
    return {
      exitCode: s.getInt32(0),
      stdout: s.getText(0),
      stderr: s.getText(1),
      payload: ExtensibleConfigCodec.read(s.getStruct(2, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for `CliSchemaReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CliSchemaReplyCodec: StructCodec<T.CliSchemaReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CliSchemaCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CliSchemaReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CliSchemaCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CliSchemaReply", disc);
    }
  },
};

/**
 * Wire codec for `CliInvokeReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CliInvokeReplyCodec: StructCodec<T.CliInvokeReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CliInvokeResultCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CliInvokeReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CliInvokeResultCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CliInvokeReply", disc);
    }
  },
};

/**
 * Wire codec for `DatabaseAdapterConfig` (1 data words, 4 pointers).
 *
 * @internal
 */
export const DatabaseAdapterConfigCodec: StructCodec<T.DatabaseAdapterConfig> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    if (v.settings != null) {
      ExtensibleConfigCodec.write(s.initStruct(1, 1, 2), v.settings, caps);
    }
    if (v.binding !== undefined) {
      s.setText(2, v.binding ?? "");
    }
    if (v.instanceId !== undefined) {
      s.setText(3, v.instanceId ?? "");
    }
    s.setBool(0, v.openExisting ?? false);
  },
  read(s, caps) {
    const out: T.DatabaseAdapterConfig = {
      pluginDataDir: s.getText(0),
      settings: ExtensibleConfigCodec.read(s.getStruct(1, 1, 2), caps),
      openExisting: s.getBool(0),
    };
    const bindingValue = s.getText(2);
    if (!(bindingValue === "")) {
      out.binding = bindingValue;
    }
    const instanceIdValue = s.getText(3);
    if (!(instanceIdValue === "")) {
      out.instanceId = instanceIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DiagnoseResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiagnoseResultCodec: StructCodec<T.DiagnoseResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.lines ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      lines: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for `DiagnoseReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DiagnoseReplyCodec: StructCodec<T.DiagnoseReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DiagnoseResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DiagnoseReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DiagnoseResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DiagnoseReply", disc);
    }
  },
};

/**
 * Wire codec for `SourceAccount` (1 data words, 4 pointers).
 *
 * @internal
 */
export const SourceAccountCodec: StructCodec<T.SourceAccount> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.accountId ?? "");
    s.setText(1, v.source ?? "");
    s.setText(2, v.marketplace ?? "");
    if (v.label !== undefined) {
      s.setText(3, v.label ?? "");
    }
    s.setBool(0, v.scanEnabled ?? false);
  },
  read(s, caps) {
    void caps;
    const out: T.SourceAccount = {
      accountId: s.getText(0),
      source: s.getText(1),
      marketplace: s.getText(2),
      scanEnabled: s.getBool(0),
    };
    const labelValue = s.getText(3);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `LoginParams` (2 data words, 11 pointers).
 *
 * @internal
 */
export const LoginParamsCodec: StructCodec<T.LoginParams> = {
  dataWords: 2,
  pointerCount: 11,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    s.setText(1, v.marketplace ?? "");
    if (v.label !== undefined) {
      s.setText(2, v.label ?? "");
    }
    if (v.email !== undefined) {
      s.setText(3, v.email ?? "");
    }
    if (v.password !== undefined) {
      s.setText(4, v.password ?? "");
    }
    s.setBool(0, v.force ?? false);
    if (v.callbackBind !== undefined) {
      s.setText(5, v.callbackBind ?? "");
    }
    if (v.callbackIpc !== undefined) {
      s.setText(6, v.callbackIpc ?? "");
    }
    if (v.callbackPublicBase !== undefined) {
      s.setText(7, v.callbackPublicBase ?? "");
    }
    s.setBool(1, v.external ?? false);
    if (v.responseUrl !== undefined) {
      s.setText(8, v.responseUrl ?? "");
    }
    s.setBool(2, v.showQr ?? false);
    if (v.timeoutSecs !== undefined) {
      s.setUint64(1, BigInt(v.timeoutSecs ?? 0));
    }
    if (v.extra != null) {
      ExtensibleConfigCodec.write(s.initStruct(9, 1, 2), v.extra, caps);
    }
    if (v.signIn != null) {
      SignInOfferCodec.write(s.initStruct(10, 0, 2), v.signIn, caps);
    }
  },
  read(s, caps) {
    const out: T.LoginParams = {
      pluginDataDir: s.getText(0),
      marketplace: s.getText(1),
      force: s.getBool(0),
      external: s.getBool(1),
      showQr: s.getBool(2),
      extra: ExtensibleConfigCodec.read(s.getStruct(9, 1, 2), caps),
      signIn: SignInOfferCodec.read(s.getStruct(10, 0, 2), caps),
    };
    const labelValue = s.getText(2);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    const emailValue = s.getText(3);
    if (!(emailValue === "")) {
      out.email = emailValue;
    }
    const passwordValue = s.getText(4);
    if (!(passwordValue === "")) {
      out.password = passwordValue;
    }
    const callbackBindValue = s.getText(5);
    if (!(callbackBindValue === "")) {
      out.callbackBind = callbackBindValue;
    }
    const callbackIpcValue = s.getText(6);
    if (!(callbackIpcValue === "")) {
      out.callbackIpc = callbackIpcValue;
    }
    const callbackPublicBaseValue = s.getText(7);
    if (!(callbackPublicBaseValue === "")) {
      out.callbackPublicBase = callbackPublicBaseValue;
    }
    const responseUrlValue = s.getText(8);
    if (!(responseUrlValue === "")) {
      out.responseUrl = responseUrlValue;
    }
    const timeoutSecsValue = Number(s.getUint64(1));
    if (!(timeoutSecsValue === 0)) {
      out.timeoutSecs = timeoutSecsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `SignInOffer` (0 data words, 2 pointers).
 *
 * @internal
 */
export const SignInOfferCodec: StructCodec<T.SignInOffer> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.path ?? "");
    if (v.origin !== undefined) {
      s.setText(1, v.origin ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.SignInOffer = {
      path: s.getText(0),
    };
    const originValue = s.getText(1);
    if (!(originValue === "")) {
      out.origin = originValue;
    }
    return out;
  },
};

/**
 * Wire codec for `SignInRequest` (0 data words, 5 pointers).
 *
 * @internal
 */
export const SignInRequestCodec: StructCodec<T.SignInRequest> = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.sessionId ?? "");
    s.setText(1, v.method ?? "");
    s.setText(2, v.target ?? "");
    {
      const list = v.headers ?? [];
      const items = s.initStructList(3, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setData(4, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      sessionId: s.getText(0),
      method: s.getText(1),
      target: s.getText(2),
      headers: s.getStructList(3, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
      body: s.getData(4),
    };
  },
};

/**
 * Wire codec for `SignInResponse` (1 data words, 3 pointers).
 *
 * @internal
 */
export const SignInResponseCodec: StructCodec<T.SignInResponse> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setUint16(0, v.status ?? 0);
    {
      const list = v.headers ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setData(1, v.body ?? EMPTY_BYTES);
    s.setBool(16, v.finished ?? false);
    {
      const list = v.form ?? [];
      const items = s.initStructList(2, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        SignInFormCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      status: s.getUint16(0),
      headers: s.getStructList(0, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
      body: s.getData(1),
      finished: s.getBool(16),
      form: s.getStructList(2, 0, 6).map((item) => SignInFormCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SignInForm` (0 data words, 6 pointers).
 *
 * @internal
 */
export const SignInFormCodec: StructCodec<T.SignInForm> = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    s.setText(0, v.action ?? "");
    if (v.note !== undefined) {
      s.setText(1, v.note ?? "");
    }
    if (v.error !== undefined) {
      s.setText(2, v.error ?? "");
    }
    {
      const list = v.fields ?? [];
      const items = s.initStructList(3, list.length, 1, 4);
      for (let i = 0; i < items.length; i++) {
        SignInFieldCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(4, v.submitLabel ?? "");
    if (v.otherLabel !== undefined) {
      s.setText(5, v.otherLabel ?? "");
    }
  },
  read(s, caps) {
    const out: T.SignInForm = {
      action: s.getText(0),
      fields: s.getStructList(3, 1, 4).map((item) => SignInFieldCodec.read(item, caps)),
      submitLabel: s.getText(4),
    };
    const noteValue = s.getText(1);
    if (!(noteValue === "")) {
      out.note = noteValue;
    }
    const errorValue = s.getText(2);
    if (!(errorValue === "")) {
      out.error = errorValue;
    }
    const otherLabelValue = s.getText(5);
    if (!(otherLabelValue === "")) {
      out.otherLabel = otherLabelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `SignInField` (1 data words, 4 pointers).
 *
 * @internal
 */
export const SignInFieldCodec: StructCodec<T.SignInField> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setText(1, v.label ?? "");
    s.setUint16(0, ord(A.SIGN_IN_FIELD_KINDS, v.kind ?? A.SIGN_IN_FIELD_KINDS[0]!, "SignInFieldKind"));
    if (v.value !== undefined) {
      s.setText(2, v.value ?? "");
    }
    {
      const list = v.options ?? [];
      const items = s.initStructList(3, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        SignInFieldOptionCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.SignInField = {
      name: s.getText(0),
      label: s.getText(1),
      kind: fromOrd(A.SIGN_IN_FIELD_KINDS, s.getUint16(0), "SignInFieldKind"),
      options: s.getStructList(3, 0, 2).map((item) => SignInFieldOptionCodec.read(item, caps)),
    };
    const valueValue = s.getText(2);
    if (!(valueValue === "")) {
      out.value = valueValue;
    }
    return out;
  },
};

/**
 * Wire codec for `SignInFieldOption` (0 data words, 2 pointers).
 *
 * @internal
 */
export const SignInFieldOptionCodec: StructCodec<T.SignInFieldOption> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.value ?? "");
    s.setText(1, v.label ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      value: s.getText(0),
      label: s.getText(1),
    };
  },
};

/**
 * Wire codec for `SignInResponseReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SignInResponseReplyCodec: StructCodec<T.SignInResponseReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SignInResponseCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SignInResponseReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SignInResponseCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SignInResponseReply", disc);
    }
  },
};

/**
 * Wire codec for `LoginResult` (0 data words, 2 pointers).
 *
 * @internal
 */
export const LoginResultCodec: StructCodec<T.LoginResult> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.account != null) {
      SourceAccountCodec.write(s.initStruct(0, 1, 4), v.account, caps);
    }
    if (v.credentials !== undefined) {
      s.setData(1, v.credentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out: T.LoginResult = {
      account: SourceAccountCodec.read(s.getStruct(0, 1, 4), caps),
    };
    const credentialsValue = s.getData(1);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `LoginStartResult` (0 data words, 2 pointers).
 *
 * @internal
 */
export const LoginStartResultCodec: StructCodec<T.LoginStartResult> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.sessionId ?? "");
    s.setText(1, v.url ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      sessionId: s.getText(0),
      url: s.getText(1),
    };
  },
};

/**
 * Wire codec for `LoginCompleteParams` (0 data words, 1 pointers).
 *
 * @internal
 */
export const LoginCompleteParamsCodec: StructCodec<T.LoginCompleteParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.sessionId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      sessionId: s.getText(0),
    };
  },
};

/**
 * Wire codec for `LoginReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const LoginReplyCodec: StructCodec<T.LoginReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          LoginResultCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("LoginReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: LoginResultCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("LoginReply", disc);
    }
  },
};

/**
 * Wire codec for `LoginStartReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const LoginStartReplyCodec: StructCodec<T.LoginStartReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          LoginStartResultCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("LoginStartReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: LoginStartResultCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("LoginStartReply", disc);
    }
  },
};

/**
 * Wire codec for `AccountCredential` (1 data words, 2 pointers).
 *
 * @internal
 */
export const AccountCredentialCodec: StructCodec<T.AccountCredential> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.accountId ?? "");
    s.setData(1, v.credentials ?? EMPTY_BYTES);
    s.setBool(0, v.refreshKeptElsewhere ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      accountId: s.getText(0),
      credentials: s.getData(1),
      refreshKeptElsewhere: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `ScanParams` (1 data words, 5 pointers).
 *
 * @internal
 */
export const ScanParamsCodec: StructCodec<T.ScanParams> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    s.setText(1, v.accountId ?? "");
    s.setUint32(0, v.pageSize ?? 0);
    s.setBool(32, v.importEpisodes ?? false);
    s.setBool(33, v.importPlusTitles ?? false);
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
    s.setText(3, v.cursor ?? "");
    s.setText(4, v.syncToken ?? "");
  },
  read(s, caps) {
    return {
      pluginDataDir: s.getText(0),
      accountId: s.getText(1),
      pageSize: s.getUint32(0),
      importEpisodes: s.getBool(32),
      importPlusTitles: s.getBool(33),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps),
      cursor: s.getText(3),
      syncToken: s.getText(4),
    };
  },
};

/**
 * Wire codec for `MediaSupport` (0 data words, 3 pointers).
 *
 * @internal
 */
export const MediaSupportCodec: StructCodec<T.MediaSupport> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setUint16List(0, (v.workKinds ?? []).map((v) => ord(A.WORK_KINDS, v, "WorkKind")));
    s.setUint16List(1, (v.lists ?? []).map((v) => ord(A.MEDIA_KINDS, v, "MediaKind")));
    s.setUint16List(2, (v.fetches ?? []).map((v) => ord(A.MEDIA_KINDS, v, "MediaKind")));
  },
  read(s, caps) {
    void caps;
    return {
      workKinds: s.getUint16List(0).map((v) => fromOrd(A.WORK_KINDS, v, "WorkKind")),
      lists: s.getUint16List(1).map((v) => fromOrd(A.MEDIA_KINDS, v, "MediaKind")),
      fetches: s.getUint16List(2).map((v) => fromOrd(A.MEDIA_KINDS, v, "MediaKind")),
    };
  },
};

/**
 * Wire codec for `Identifier` (1 data words, 2 pointers).
 *
 * @internal
 */
export const IdentifierCodec: StructCodec<T.Identifier> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.IDENTIFIER_SCHEMES, v.scheme ?? A.IDENTIFIER_SCHEMES[0]!, "IdentifierScheme"));
    s.setText(0, v.value ?? "");
    if (v.marketplace !== undefined) {
      s.setText(1, v.marketplace ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.Identifier = {
      scheme: fromOrd(A.IDENTIFIER_SCHEMES, s.getUint16(0), "IdentifierScheme"),
      value: s.getText(0),
    };
    const marketplaceValue = s.getText(1);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `Credit` (1 data words, 2 pointers).
 *
 * @internal
 */
export const CreditCodec: StructCodec<T.Credit> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint16(0, ord(A.CREDIT_ROLES, v.role ?? A.CREDIT_ROLES[0]!, "CreditRole"));
    s.setUint16(1, ord(A.CREDIT_LEVELS, v.level ?? A.CREDIT_LEVELS[0]!, "CreditLevel"));
    if (v.storeContributorId !== undefined) {
      s.setText(1, v.storeContributorId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.Credit = {
      name: s.getText(0),
      role: fromOrd(A.CREDIT_ROLES, s.getUint16(0), "CreditRole"),
      level: fromOrd(A.CREDIT_LEVELS, s.getUint16(1), "CreditLevel"),
    };
    const storeContributorIdValue = s.getText(1);
    if (!(storeContributorIdValue === "")) {
      out.storeContributorId = storeContributorIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `GenreLabelPiece` (0 data words, 2 pointers).
 *
 * @internal
 */
export const GenreLabelPieceCodec: StructCodec<T.GenreLabelPiece> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    if (v.sourceId !== undefined) {
      s.setText(1, v.sourceId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.GenreLabelPiece = {
      name: s.getText(0),
    };
    const sourceIdValue = s.getText(1);
    if (!(sourceIdValue === "")) {
      out.sourceId = sourceIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `GenreLabel` (0 data words, 1 pointers).
 *
 * @internal
 */
export const GenreLabelCodec: StructCodec<T.GenreLabel> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.path ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        GenreLabelPieceCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      path: s.getStructList(0, 0, 2).map((item) => GenreLabelPieceCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SeriesEntry` (0 data words, 3 pointers).
 *
 * @internal
 */
export const SeriesEntryCodec: StructCodec<T.SeriesEntry> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    if (v.position !== undefined) {
      s.setText(1, v.position ?? "");
    }
    if (v.storeSeriesId !== undefined) {
      s.setText(2, v.storeSeriesId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.SeriesEntry = {
      name: s.getText(0),
    };
    const positionValue = s.getText(1);
    if (!(positionValue === "")) {
      out.position = positionValue;
    }
    const storeSeriesIdValue = s.getText(2);
    if (!(storeSeriesIdValue === "")) {
      out.storeSeriesId = storeSeriesIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ScanBook` (3 data words, 16 pointers).
 *
 * @internal
 */
export const ScanBookCodec: StructCodec<T.ScanBook> = {
  dataWords: 3,
  pointerCount: 16,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    s.setText(1, v.productId ?? "");
    s.setText(2, v.title ?? "");
    if (v.marketplace !== undefined) {
      s.setText(3, v.marketplace ?? "");
    }
    if (v.publisher !== undefined) {
      s.setText(4, v.publisher ?? "");
    }
    if (v.lengthMinutes !== undefined) {
      s.setInt64(0, v.lengthMinutes ?? 0);
    }
    if (v.subtitle !== undefined) {
      s.setText(5, v.subtitle ?? "");
    }
    s.setUint16(4, ord(A.WORK_KINDS, v.workKind ?? A.WORK_KINDS[0]!, "WorkKind"));
    s.setUint16(5, ord(A.EXPRESSION_KINDS, v.expressionKind ?? A.EXPRESSION_KINDS[0]!, "ExpressionKind"));
    s.setUint16(6, ord(A.MEDIA_KINDS, v.mediaKind ?? A.MEDIA_KINDS[0]!, "MediaKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(6, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(7, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(8, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.parentProductId !== undefined) {
      s.setText(9, v.parentProductId ?? "");
    }
    if (v.language !== undefined) {
      s.setText(10, v.language ?? "");
    }
    s.setUint16(7, ord(A.ABRIDGEMENTS, v.abridgement ?? A.ABRIDGEMENTS[0]!, "Abridgement"));
    if (v.publishedAt !== undefined) {
      s.setText(11, v.publishedAt ?? "");
    }
    if (v.purchasedAt !== undefined) {
      s.setText(12, v.purchasedAt ?? "");
    }
    {
      const list = v.genres ?? [];
      const items = s.initStructList(13, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        GenreLabelCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint16(8, ord(A.EXPLICITNESSS, v.explicitness ?? A.EXPLICITNESSS[0]!, "Explicitness"));
    if (v.description !== undefined) {
      s.setText(14, v.description ?? "");
    }
    s.setUint16(9, ord(A.SCAN_ENTITLEMENTS, v.entitlement ?? A.SCAN_ENTITLEMENTS[0]!, "ScanEntitlement"));
    s.setUint16(10, ord(A.HOLDING_ACCESSS, v.access ?? A.HOLDING_ACCESSS[0]!, "HoldingAccess"));
    if (v.coverUrl !== undefined) {
      s.setText(15, v.coverUrl ?? "");
    }
  },
  read(s, caps) {
    const out: T.ScanBook = {
      accountId: s.getText(0),
      productId: s.getText(1),
      title: s.getText(2),
      workKind: fromOrd(A.WORK_KINDS, s.getUint16(4), "WorkKind"),
      expressionKind: fromOrd(A.EXPRESSION_KINDS, s.getUint16(5), "ExpressionKind"),
      mediaKind: fromOrd(A.MEDIA_KINDS, s.getUint16(6), "MediaKind"),
      identifiers: s.getStructList(6, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(7, 1, 2).map((item) => CreditCodec.read(item, caps)),
      seriesEntries: s.getStructList(8, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      abridgement: fromOrd(A.ABRIDGEMENTS, s.getUint16(7), "Abridgement"),
      genres: s.getStructList(13, 0, 1).map((item) => GenreLabelCodec.read(item, caps)),
      explicitness: fromOrd(A.EXPLICITNESSS, s.getUint16(8), "Explicitness"),
      entitlement: fromOrd(A.SCAN_ENTITLEMENTS, s.getUint16(9), "ScanEntitlement"),
      access: fromOrd(A.HOLDING_ACCESSS, s.getUint16(10), "HoldingAccess"),
    };
    const marketplaceValue = s.getText(3);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    const publisherValue = s.getText(4);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const lengthMinutesValue = s.getInt64(0);
    if (!(lengthMinutesValue === 0n)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const subtitleValue = s.getText(5);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const parentProductIdValue = s.getText(9);
    if (!(parentProductIdValue === "")) {
      out.parentProductId = parentProductIdValue;
    }
    const languageValue = s.getText(10);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const publishedAtValue = s.getText(11);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const purchasedAtValue = s.getText(12);
    if (!(purchasedAtValue === "")) {
      out.purchasedAt = purchasedAtValue;
    }
    const descriptionValue = s.getText(14);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const coverUrlValue = s.getText(15);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ScanPage` (1 data words, 5 pointers).
 *
 * @internal
 */
export const ScanPageCodec: StructCodec<T.ScanPage> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    {
      const list = v.books ?? [];
      const items = s.initStructList(0, list.length, 3, 16);
      for (let i = 0; i < items.length; i++) {
        ScanBookCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(1, v.removed ?? []);
    s.setText(2, v.nextCursor ?? "");
    s.setText(3, v.syncToken ?? "");
    s.setBool(0, v.complete ?? false);
    s.setUint32(1, v.storePages ?? 0);
    if (v.refreshedCredentials !== undefined) {
      s.setData(4, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out: T.ScanPage = {
      books: s.getStructList(0, 3, 16).map((item) => ScanBookCodec.read(item, caps)),
      removed: s.getTextList(1),
      nextCursor: s.getText(2),
      syncToken: s.getText(3),
      complete: s.getBool(0),
      storePages: s.getUint32(1),
    };
    const refreshedCredentialsValue = s.getData(4);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ScanReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ScanReplyCodec: StructCodec<T.ScanReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ScanPageCodec.write(s.initStruct(0, 1, 5), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ScanReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ScanPageCodec.read(s.getStruct(0, 1, 5), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ScanReply", disc);
    }
  },
};

/**
 * Wire codec for `FetchOptions` (1 data words, 2 pointers).
 *
 * @internal
 */
export const FetchOptionsCodec: StructCodec<T.FetchOptions> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.downloadCover ?? false);
    s.setBool(1, v.downloadPdf ?? false);
    s.setText(0, v.coverSize ?? "");
    s.setText(1, v.chapterLayout ?? "");
    s.setBool(2, v.downloadClipsBookmarks ?? false);
    s.setBool(3, v.retainAaxFile ?? false);
    s.setUint32(1, v.downloadSpeedLimitKbps ?? 0);
    s.setBool(4, v.saveMetadataJson ?? false);
    s.setBool(5, v.recordsOnly ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      downloadCover: s.getBool(0),
      downloadPdf: s.getBool(1),
      coverSize: s.getText(0),
      chapterLayout: s.getText(1),
      downloadClipsBookmarks: s.getBool(2),
      retainAaxFile: s.getBool(3),
      downloadSpeedLimitKbps: s.getUint32(1),
      saveMetadataJson: s.getBool(4),
      recordsOnly: s.getBool(5),
    };
  },
};

/**
 * Wire codec for `FetchTitleParams` (1 data words, 8 pointers).
 *
 * @internal
 */
export const FetchTitleParamsCodec: StructCodec<T.FetchTitleParams> = {
  dataWords: 1,
  pointerCount: 8,
  write(s, v, caps) {
    s.setText(0, v.pluginDataDir ?? "");
    s.setText(1, v.accountId ?? "");
    s.setText(2, v.titleId ?? "");
    if (v.credentials !== undefined) {
      s.setData(3, v.credentials ?? EMPTY_BYTES);
    }
    if (v.sourceConfig != null) {
      ExtensibleConfigCodec.write(s.initStruct(4, 1, 2), v.sourceConfig, caps);
    }
    if (v.fetch != null) {
      FetchOptionsCodec.write(s.initStruct(5, 1, 2), v.fetch, caps);
    }
    s.setBool(0, v.refreshKeptElsewhere ?? false);
    {
      const list = v.resume ?? [];
      const items = s.initStructList(6, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        FetchResumeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.accountPermissions ?? [];
      const items = s.initStructList(7, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        AccountPermissionGrantCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.FetchTitleParams = {
      pluginDataDir: s.getText(0),
      accountId: s.getText(1),
      titleId: s.getText(2),
      sourceConfig: ExtensibleConfigCodec.read(s.getStruct(4, 1, 2), caps),
      fetch: FetchOptionsCodec.read(s.getStruct(5, 1, 2), caps),
      refreshKeptElsewhere: s.getBool(0),
      resume: s.getStructList(6, 1, 2).map((item) => FetchResumeCodec.read(item, caps)),
      accountPermissions: s.getStructList(7, 0, 2).map((item) => AccountPermissionGrantCodec.read(item, caps)),
    };
    const credentialsValue = s.getData(3);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `AccountPermissionGrant` (0 data words, 2 pointers).
 *
 * @internal
 */
export const AccountPermissionGrantCodec: StructCodec<T.AccountPermissionGrant> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.permission ?? "");
    s.setText(1, v.service ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      permission: s.getText(0),
      service: s.getText(1),
    };
  },
};

/**
 * Wire codec for `FetchResume` (1 data words, 2 pointers).
 *
 * @internal
 */
export const FetchResumeCodec: StructCodec<T.FetchResume> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setUint64(0, BigInt(v.offset ?? 0));
    if (v.validator !== undefined) {
      s.setText(1, v.validator ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.FetchResume = {
      key: s.getText(0),
      offset: Number(s.getUint64(0)),
    };
    const validatorValue = s.getText(1);
    if (!(validatorValue === "")) {
      out.validator = validatorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ChapterMarker` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ChapterMarkerCodec: StructCodec<T.ChapterMarker> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.title ?? "");
    s.setUint64(0, BigInt(v.startMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      title: s.getText(0),
      startMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `SourceAccounts` (0 data words, 1 pointers).
 *
 * @internal
 */
export const SourceAccountsCodec: StructCodec<T.SourceAccounts> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.accounts ?? [];
      const items = s.initStructList(0, list.length, 1, 4);
      for (let i = 0; i < items.length; i++) {
        SourceAccountCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      accounts: s.getStructList(0, 1, 4).map((item) => SourceAccountCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SourceAccountsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SourceAccountsReplyCodec: StructCodec<T.SourceAccountsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SourceAccountsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SourceAccountsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SourceAccountsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SourceAccountsReply", disc);
    }
  },
};

/**
 * Wire codec for `SearchCatalogParams` (2 data words, 3 pointers).
 *
 * @internal
 */
export const SearchCatalogParamsCodec: StructCodec<T.SearchCatalogParams> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.query ?? "");
    s.setText(1, v.region ?? "");
    s.setUint32(0, v.limit ?? 0);
    s.setUint32(1, v.page ?? 0);
    s.setUint16(4, ord(A.CATALOG_SORTS, v.sort ?? A.CATALOG_SORTS[0]!, "CatalogSort"));
    s.setUint16(5, ord(A.CATALOG_FIELDS, v.field ?? A.CATALOG_FIELDS[0]!, "CatalogField"));
    if (v.language !== undefined) {
      s.setText(2, v.language ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.SearchCatalogParams = {
      query: s.getText(0),
      region: s.getText(1),
      limit: s.getUint32(0),
      page: s.getUint32(1),
      sort: fromOrd(A.CATALOG_SORTS, s.getUint16(4), "CatalogSort"),
      field: fromOrd(A.CATALOG_FIELDS, s.getUint16(5), "CatalogField"),
    };
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ExpandCandidatesParams` (1 data words, 10 pointers).
 *
 * @internal
 */
export const ExpandCandidatesParamsCodec: StructCodec<T.ExpandCandidatesParams> = {
  dataWords: 1,
  pointerCount: 10,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.source ?? "");
    s.setText(1, v.productId ?? "");
    s.setText(2, v.title ?? "");
    if (v.authors !== undefined) {
      s.setText(3, v.authors ?? "");
    }
    if (v.narrators !== undefined) {
      s.setText(4, v.narrators ?? "");
    }
    if (v.series !== undefined) {
      s.setText(5, v.series ?? "");
    }
    if (v.seriesAsin !== undefined) {
      s.setText(6, v.seriesAsin ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(7, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(8, v.isbn ?? "");
    }
    s.setText(9, v.region ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    const out: T.ExpandCandidatesParams = {
      source: s.getText(0),
      productId: s.getText(1),
      title: s.getText(2),
      region: s.getText(9),
      limit: s.getUint32(0),
    };
    const authorsValue = s.getText(3);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const narratorsValue = s.getText(4);
    if (!(narratorsValue === "")) {
      out.narrators = narratorsValue;
    }
    const seriesValue = s.getText(5);
    if (!(seriesValue === "")) {
      out.series = seriesValue;
    }
    const seriesAsinValue = s.getText(6);
    if (!(seriesAsinValue === "")) {
      out.seriesAsin = seriesAsinValue;
    }
    const asinValue = s.getText(7);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(8);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PurchaseHintParams` (1 data words, 6 pointers).
 *
 * @internal
 */
export const PurchaseHintParamsCodec: StructCodec<T.PurchaseHintParams> = {
  dataWords: 1,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    if (v.productId !== undefined) {
      s.setText(0, v.productId ?? "");
    }
    if (v.title !== undefined) {
      s.setText(1, v.title ?? "");
    }
    if (v.authors !== undefined) {
      s.setText(2, v.authors ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(3, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(4, v.isbn ?? "");
    }
    s.setText(5, v.region ?? "");
    s.setBool(0, v.withPrice ?? false);
    s.setUint16(1, ord(A.PRICE_LOOKUPS, v.lookup ?? A.PRICE_LOOKUPS[0]!, "PriceLookup"));
  },
  read(s, caps) {
    void caps;
    const out: T.PurchaseHintParams = {
      region: s.getText(5),
      withPrice: s.getBool(0),
      lookup: fromOrd(A.PRICE_LOOKUPS, s.getUint16(1), "PriceLookup"),
    };
    const productIdValue = s.getText(0);
    if (!(productIdValue === "")) {
      out.productId = productIdValue;
    }
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const authorsValue = s.getText(2);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const asinValue = s.getText(3);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(4);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ListDealsParams` (1 data words, 0 pointers).
 *
 * @internal
 */
export const ListDealsParamsCodec: StructCodec<T.ListDealsParams> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ListDealsParams = {
    };
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `CatalogDetailParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const CatalogDetailParamsCodec: StructCodec<T.CatalogDetailParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.isbn !== undefined) {
      s.setText(1, v.isbn ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.CatalogDetailParams = {
      productId: s.getText(0),
    };
    const isbnValue = s.getText(1);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `RevokeAccountParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const RevokeAccountParamsCodec: StructCodec<T.RevokeAccountParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.accountId ?? "");
    if (v.credentials !== undefined) {
      s.setData(1, v.credentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.RevokeAccountParams = {
      accountId: s.getText(0),
    };
    const credentialsValue = s.getData(1);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `CatalogHit` (9 data words, 21 pointers).
 *
 * @internal
 */
export const CatalogHitCodec: StructCodec<T.CatalogHit> = {
  dataWords: 9,
  pointerCount: 21,
  write(s, v, caps) {
    s.setText(0, v.productId ?? "");
    s.setText(1, v.title ?? "");
    if (v.url !== undefined) {
      s.setText(2, v.url ?? "");
    }
    if (v.coverUrl !== undefined) {
      s.setText(3, v.coverUrl ?? "");
    }
    s.setText(4, v.origin ?? "");
    if (v.subtitle !== undefined) {
      s.setText(5, v.subtitle ?? "");
    }
    if (v.description !== undefined) {
      s.setText(6, v.description ?? "");
    }
    if (v.publisher !== undefined) {
      s.setText(7, v.publisher ?? "");
    }
    if (v.lengthMinutes !== undefined) {
      s.setInt64(0, v.lengthMinutes ?? 0);
    }
    if (v.publishedAt !== undefined) {
      s.setText(8, v.publishedAt ?? "");
    }
    {
      const list = v.genres ?? [];
      const items = s.initStructList(9, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        GenreLabelCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.language !== undefined) {
      s.setText(10, v.language ?? "");
    }
    if (v.priceCents !== undefined) {
      s.setInt64(1, v.priceCents ?? 0);
    }
    if (v.currency !== undefined) {
      s.setText(11, v.currency ?? "");
    }
    if (v.priceLabel !== undefined) {
      s.setText(12, v.priceLabel ?? "");
    }
    if (v.ratingOverall !== undefined) {
      s.setFloat64(2, v.ratingOverall ?? 0);
    }
    if (v.ratingCount !== undefined) {
      s.setInt64(3, v.ratingCount ?? 0);
    }
    s.setUint16(16, ord(A.ABRIDGEMENTS, v.abridgement ?? A.ABRIDGEMENTS[0]!, "Abridgement"));
    s.setUint16(17, ord(A.WORK_KINDS, v.workKind ?? A.WORK_KINDS[0]!, "WorkKind"));
    s.setUint16(18, ord(A.EXPRESSION_KINDS, v.expressionKind ?? A.EXPRESSION_KINDS[0]!, "ExpressionKind"));
    s.setUint16(19, ord(A.MEDIA_KINDS, v.mediaKind ?? A.MEDIA_KINDS[0]!, "MediaKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(13, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(14, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(15, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.parentProductId !== undefined) {
      s.setText(16, v.parentProductId ?? "");
    }
    if (v.rankHint !== undefined) {
      s.setUint32(10, v.rankHint ?? 0);
    }
    s.setUint16(22, ord(A.EXPLICITNESSS, v.explicitness ?? A.EXPLICITNESSS[0]!, "Explicitness"));
    if (v.sampleUrl !== undefined) {
      s.setText(17, v.sampleUrl ?? "");
    }
    if (v.regularPriceCents !== undefined) {
      s.setInt64(6, v.regularPriceCents ?? 0);
    }
    if (v.regularPriceLabel !== undefined) {
      s.setText(18, v.regularPriceLabel ?? "");
    }
    if (v.saleEndsAt !== undefined) {
      s.setText(19, v.saleEndsAt ?? "");
    }
    if (v.creditPrice !== undefined) {
      s.setInt64(7, v.creditPrice ?? 0);
    }
    if (v.creditSale !== undefined) {
      s.setUint16(23, ord(A.CREDIT_SALES, v.creditSale ?? A.CREDIT_SALES[0]!, "CreditSale"));
    }
    if (v.memberPriceCents !== undefined) {
      s.setInt64(8, v.memberPriceCents ?? 0);
    }
    if (v.memberPriceLabel !== undefined) {
      s.setText(20, v.memberPriceLabel ?? "");
    }
  },
  read(s, caps) {
    const out: T.CatalogHit = {
      productId: s.getText(0),
      title: s.getText(1),
      origin: s.getText(4),
      genres: s.getStructList(9, 0, 1).map((item) => GenreLabelCodec.read(item, caps)),
      abridgement: fromOrd(A.ABRIDGEMENTS, s.getUint16(16), "Abridgement"),
      workKind: fromOrd(A.WORK_KINDS, s.getUint16(17), "WorkKind"),
      expressionKind: fromOrd(A.EXPRESSION_KINDS, s.getUint16(18), "ExpressionKind"),
      mediaKind: fromOrd(A.MEDIA_KINDS, s.getUint16(19), "MediaKind"),
      identifiers: s.getStructList(13, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(14, 1, 2).map((item) => CreditCodec.read(item, caps)),
      seriesEntries: s.getStructList(15, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      explicitness: fromOrd(A.EXPLICITNESSS, s.getUint16(22), "Explicitness"),
    };
    const urlValue = s.getText(2);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const coverUrlValue = s.getText(3);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    const subtitleValue = s.getText(5);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const descriptionValue = s.getText(6);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const publisherValue = s.getText(7);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const lengthMinutesValue = s.getInt64(0);
    if (!(lengthMinutesValue === 0n)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const publishedAtValue = s.getText(8);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const languageValue = s.getText(10);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const priceCentsValue = s.getInt64(1);
    if (!(priceCentsValue === 0n)) {
      out.priceCents = priceCentsValue;
    }
    const currencyValue = s.getText(11);
    if (!(currencyValue === "")) {
      out.currency = currencyValue;
    }
    const priceLabelValue = s.getText(12);
    if (!(priceLabelValue === "")) {
      out.priceLabel = priceLabelValue;
    }
    const ratingOverallValue = s.getFloat64(2);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingCountValue = s.getInt64(3);
    if (!(ratingCountValue === 0n)) {
      out.ratingCount = ratingCountValue;
    }
    const parentProductIdValue = s.getText(16);
    if (!(parentProductIdValue === "")) {
      out.parentProductId = parentProductIdValue;
    }
    const rankHintValue = s.getUint32(10);
    if (!(rankHintValue === 0)) {
      out.rankHint = rankHintValue;
    }
    const sampleUrlValue = s.getText(17);
    if (!(sampleUrlValue === "")) {
      out.sampleUrl = sampleUrlValue;
    }
    const regularPriceCentsValue = s.getInt64(6);
    if (!(regularPriceCentsValue === 0n)) {
      out.regularPriceCents = regularPriceCentsValue;
    }
    const regularPriceLabelValue = s.getText(18);
    if (!(regularPriceLabelValue === "")) {
      out.regularPriceLabel = regularPriceLabelValue;
    }
    const saleEndsAtValue = s.getText(19);
    if (!(saleEndsAtValue === "")) {
      out.saleEndsAt = saleEndsAtValue;
    }
    const creditPriceValue = s.getInt64(7);
    if (!(creditPriceValue === 0n)) {
      out.creditPrice = creditPriceValue;
    }
    const creditSaleValue = fromOrd(A.CREDIT_SALES, s.getUint16(23), "CreditSale");
    if (!(creditSaleValue === "unknown")) {
      out.creditSale = creditSaleValue;
    }
    const memberPriceCentsValue = s.getInt64(8);
    if (!(memberPriceCentsValue === 0n)) {
      out.memberPriceCents = memberPriceCentsValue;
    }
    const memberPriceLabelValue = s.getText(20);
    if (!(memberPriceLabelValue === "")) {
      out.memberPriceLabel = memberPriceLabelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `CatalogHits` (0 data words, 1 pointers).
 *
 * @internal
 */
export const CatalogHitsCodec: StructCodec<T.CatalogHits> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.hits ?? [];
      const items = s.initStructList(0, list.length, 9, 21);
      for (let i = 0; i < items.length; i++) {
        CatalogHitCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      hits: s.getStructList(0, 9, 21).map((item) => CatalogHitCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `CatalogHitsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CatalogHitsReplyCodec: StructCodec<T.CatalogHitsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CatalogHitsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CatalogHitsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CatalogHitsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CatalogHitsReply", disc);
    }
  },
};

/**
 * Wire codec for `CatalogDetail` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CatalogDetailCodec: StructCodec<T.CatalogDetail> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.hit != null) {
      CatalogHitCodec.write(s.initStruct(0, 9, 21), v.hit, caps);
    }
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      hit: CatalogHitCodec.read(s.getStruct(0, 9, 21), caps),
    };
  },
};

/**
 * Wire codec for `CatalogDetailReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const CatalogDetailReplyCodec: StructCodec<T.CatalogDetailReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CatalogDetailCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("CatalogDetailReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CatalogDetailCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("CatalogDetailReply", disc);
    }
  },
};

/**
 * Wire codec for `ListSeriesParams` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ListSeriesParamsCodec: StructCodec<T.ListSeriesParams> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.storeSeriesId ?? "");
    if (v.name !== undefined) {
      s.setText(1, v.name ?? "");
    }
    s.setText(2, v.region ?? "");
    s.setUint32(0, v.page ?? 0);
    s.setUint32(1, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    const out: T.ListSeriesParams = {
      storeSeriesId: s.getText(0),
      region: s.getText(2),
      page: s.getUint32(0),
      limit: s.getUint32(1),
    };
    const nameValue = s.getText(1);
    if (!(nameValue === "")) {
      out.name = nameValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ListContributorParams` (2 data words, 3 pointers).
 *
 * @internal
 */
export const ListContributorParamsCodec: StructCodec<T.ListContributorParams> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.storeContributorId ?? "");
    if (v.name !== undefined) {
      s.setText(1, v.name ?? "");
    }
    s.setUint16(0, ord(A.CREDIT_ROLES, v.role ?? A.CREDIT_ROLES[0]!, "CreditRole"));
    s.setText(2, v.region ?? "");
    s.setUint32(1, v.page ?? 0);
    s.setUint32(2, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    const out: T.ListContributorParams = {
      storeContributorId: s.getText(0),
      role: fromOrd(A.CREDIT_ROLES, s.getUint16(0), "CreditRole"),
      region: s.getText(2),
      page: s.getUint32(1),
      limit: s.getUint32(2),
    };
    const nameValue = s.getText(1);
    if (!(nameValue === "")) {
      out.name = nameValue;
    }
    return out;
  },
};

/**
 * Wire codec for `EntityProfile` (0 data words, 4 pointers).
 *
 * @internal
 */
export const EntityProfileCodec: StructCodec<T.EntityProfile> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    if (v.name !== undefined) {
      s.setText(0, v.name ?? "");
    }
    if (v.description !== undefined) {
      s.setText(1, v.description ?? "");
    }
    if (v.imageUrl !== undefined) {
      s.setText(2, v.imageUrl ?? "");
    }
    if (v.url !== undefined) {
      s.setText(3, v.url ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.EntityProfile = {
    };
    const nameValue = s.getText(0);
    if (!(nameValue === "")) {
      out.name = nameValue;
    }
    const descriptionValue = s.getText(1);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const imageUrlValue = s.getText(2);
    if (!(imageUrlValue === "")) {
      out.imageUrl = imageUrlValue;
    }
    const urlValue = s.getText(3);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `EntityListing` (2 data words, 2 pointers).
 *
 * @internal
 */
export const EntityListingCodec: StructCodec<T.EntityListing> = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.profile != null) {
      EntityProfileCodec.write(s.initStruct(0, 0, 4), v.profile, caps);
    }
    {
      const list = v.hits ?? [];
      const items = s.initStructList(1, list.length, 9, 21);
      for (let i = 0; i < items.length; i++) {
        CatalogHitCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.nextPage !== undefined) {
      s.setUint32(1, v.nextPage ?? 0);
    }
    if (v.total !== undefined) {
      s.setUint32(2, v.total ?? 0);
    }
  },
  read(s, caps) {
    const out: T.EntityListing = {
      found: s.getBool(0),
      profile: EntityProfileCodec.read(s.getStruct(0, 0, 4), caps),
      hits: s.getStructList(1, 9, 21).map((item) => CatalogHitCodec.read(item, caps)),
    };
    const nextPageValue = s.getUint32(1);
    if (!(nextPageValue === 0)) {
      out.nextPage = nextPageValue;
    }
    const totalValue = s.getUint32(2);
    if (!(totalValue === 0)) {
      out.total = totalValue;
    }
    return out;
  },
};

/**
 * Wire codec for `EntityListingReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EntityListingReplyCodec: StructCodec<T.EntityListingReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          EntityListingCodec.write(s.initStruct(0, 2, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EntityListingReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: EntityListingCodec.read(s.getStruct(0, 2, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EntityListingReply", disc);
    }
  },
};

/**
 * Wire codec for `FeedAttribution` (0 data words, 2 pointers).
 *
 * @internal
 */
export const FeedAttributionCodec: StructCodec<T.FeedAttribution> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.label ?? "");
    if (v.url !== undefined) {
      s.setText(1, v.url ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.FeedAttribution = {
      label: s.getText(0),
    };
    const urlValue = s.getText(1);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FeedDescriptor` (1 data words, 7 pointers).
 *
 * @internal
 */
export const FeedDescriptorCodec: StructCodec<T.FeedDescriptor> = {
  dataWords: 1,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.feedId ?? "");
    s.setText(1, v.title ?? "");
    if (v.subtitle !== undefined) {
      s.setText(2, v.subtitle ?? "");
    }
    s.setUint16(0, ord(A.FEED_KINDS, v.kind ?? A.FEED_KINDS[0]!, "FeedKind"));
    s.setTextList(3, v.regions ?? []);
    s.setTextList(4, v.languages ?? []);
    if (v.refreshEveryHours !== undefined) {
      s.setUint32(1, v.refreshEveryHours ?? 0);
    }
    if (v.attribution != null) {
      FeedAttributionCodec.write(s.initStruct(5, 0, 2), v.attribution, caps);
    }
    s.setUint16List(6, (v.mediaKinds ?? []).map((v) => ord(A.MEDIA_KINDS, v, "MediaKind")));
  },
  read(s, caps) {
    const out: T.FeedDescriptor = {
      feedId: s.getText(0),
      title: s.getText(1),
      kind: fromOrd(A.FEED_KINDS, s.getUint16(0), "FeedKind"),
      regions: s.getTextList(3),
      languages: s.getTextList(4),
      attribution: FeedAttributionCodec.read(s.getStruct(5, 0, 2), caps),
      mediaKinds: s.getUint16List(6).map((v) => fromOrd(A.MEDIA_KINDS, v, "MediaKind")),
    };
    const subtitleValue = s.getText(2);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const refreshEveryHoursValue = s.getUint32(1);
    if (!(refreshEveryHoursValue === 0)) {
      out.refreshEveryHours = refreshEveryHoursValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FeedList` (0 data words, 1 pointers).
 *
 * @internal
 */
export const FeedListCodec: StructCodec<T.FeedList> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.feeds ?? [];
      const items = s.initStructList(0, list.length, 1, 7);
      for (let i = 0; i < items.length; i++) {
        FeedDescriptorCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      feeds: s.getStructList(0, 1, 7).map((item) => FeedDescriptorCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `FeedListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FeedListReplyCodec: StructCodec<T.FeedListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          FeedListCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FeedListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: FeedListCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FeedListReply", disc);
    }
  },
};

/**
 * Wire codec for `ReadFeedParams` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ReadFeedParamsCodec: StructCodec<T.ReadFeedParams> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.feedId ?? "");
    s.setText(1, v.region ?? "");
    s.setText(2, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      feedId: s.getText(0),
      region: s.getText(1),
      cursor: s.getText(2),
      limit: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `FeedEntry` (2 data words, 1 pointers).
 *
 * @internal
 */
export const FeedEntryCodec: StructCodec<T.FeedEntry> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    s.setUint32(0, v.rank ?? 0);
    if (v.previousRank !== undefined) {
      s.setUint32(1, v.previousRank ?? 0);
    }
    if (v.weeksOnList !== undefined) {
      s.setUint32(2, v.weeksOnList ?? 0);
    }
    if (v.hit != null) {
      CatalogHitCodec.write(s.initStruct(0, 9, 21), v.hit, caps);
    }
  },
  read(s, caps) {
    const out: T.FeedEntry = {
      rank: s.getUint32(0),
      hit: CatalogHitCodec.read(s.getStruct(0, 9, 21), caps),
    };
    const previousRankValue = s.getUint32(1);
    if (!(previousRankValue === 0)) {
      out.previousRank = previousRankValue;
    }
    const weeksOnListValue = s.getUint32(2);
    if (!(weeksOnListValue === 0)) {
      out.weeksOnList = weeksOnListValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FeedPage` (0 data words, 3 pointers).
 *
 * @internal
 */
export const FeedPageCodec: StructCodec<T.FeedPage> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.listDate !== undefined) {
      s.setText(0, v.listDate ?? "");
    }
    {
      const list = v.entries ?? [];
      const items = s.initStructList(1, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        FeedEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.nextCursor !== undefined) {
      s.setText(2, v.nextCursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.FeedPage = {
      entries: s.getStructList(1, 2, 1).map((item) => FeedEntryCodec.read(item, caps)),
    };
    const listDateValue = s.getText(0);
    if (!(listDateValue === "")) {
      out.listDate = listDateValue;
    }
    const nextCursorValue = s.getText(2);
    if (!(nextCursorValue === "")) {
      out.nextCursor = nextCursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FeedPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FeedPageReplyCodec: StructCodec<T.FeedPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          FeedPageCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FeedPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: FeedPageCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FeedPageReply", disc);
    }
  },
};

/**
 * Wire codec for `PurchaseHint` (6 data words, 9 pointers).
 *
 * @internal
 */
export const PurchaseHintCodec: StructCodec<T.PurchaseHint> = {
  dataWords: 6,
  pointerCount: 9,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.title !== undefined) {
      s.setText(1, v.title ?? "");
    }
    if (v.url !== undefined) {
      s.setText(2, v.url ?? "");
    }
    if (v.priceCents !== undefined) {
      s.setInt64(0, v.priceCents ?? 0);
    }
    if (v.currency !== undefined) {
      s.setText(3, v.currency ?? "");
    }
    if (v.priceLabel !== undefined) {
      s.setText(4, v.priceLabel ?? "");
    }
    if (v.listPriceCents !== undefined) {
      s.setInt64(1, v.listPriceCents ?? 0);
    }
    if (v.listPriceLabel !== undefined) {
      s.setText(5, v.listPriceLabel ?? "");
    }
    if (v.memberPriceCents !== undefined) {
      s.setInt64(2, v.memberPriceCents ?? 0);
    }
    if (v.memberPriceLabel !== undefined) {
      s.setText(6, v.memberPriceLabel ?? "");
    }
    if (v.regularPriceCents !== undefined) {
      s.setInt64(3, v.regularPriceCents ?? 0);
    }
    if (v.regularPriceLabel !== undefined) {
      s.setText(7, v.regularPriceLabel ?? "");
    }
    if (v.saleEndsAt !== undefined) {
      s.setText(8, v.saleEndsAt ?? "");
    }
    if (v.creditPrice !== undefined) {
      s.setInt64(4, v.creditPrice ?? 0);
    }
    if (v.creditSale !== undefined) {
      s.setUint16(20, ord(A.CREDIT_SALES, v.creditSale ?? A.CREDIT_SALES[0]!, "CreditSale"));
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PurchaseHint = {
      productId: s.getText(0),
    };
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const urlValue = s.getText(2);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const priceCentsValue = s.getInt64(0);
    if (!(priceCentsValue === 0n)) {
      out.priceCents = priceCentsValue;
    }
    const currencyValue = s.getText(3);
    if (!(currencyValue === "")) {
      out.currency = currencyValue;
    }
    const priceLabelValue = s.getText(4);
    if (!(priceLabelValue === "")) {
      out.priceLabel = priceLabelValue;
    }
    const listPriceCentsValue = s.getInt64(1);
    if (!(listPriceCentsValue === 0n)) {
      out.listPriceCents = listPriceCentsValue;
    }
    const listPriceLabelValue = s.getText(5);
    if (!(listPriceLabelValue === "")) {
      out.listPriceLabel = listPriceLabelValue;
    }
    const memberPriceCentsValue = s.getInt64(2);
    if (!(memberPriceCentsValue === 0n)) {
      out.memberPriceCents = memberPriceCentsValue;
    }
    const memberPriceLabelValue = s.getText(6);
    if (!(memberPriceLabelValue === "")) {
      out.memberPriceLabel = memberPriceLabelValue;
    }
    const regularPriceCentsValue = s.getInt64(3);
    if (!(regularPriceCentsValue === 0n)) {
      out.regularPriceCents = regularPriceCentsValue;
    }
    const regularPriceLabelValue = s.getText(7);
    if (!(regularPriceLabelValue === "")) {
      out.regularPriceLabel = regularPriceLabelValue;
    }
    const saleEndsAtValue = s.getText(8);
    if (!(saleEndsAtValue === "")) {
      out.saleEndsAt = saleEndsAtValue;
    }
    const creditPriceValue = s.getInt64(4);
    if (!(creditPriceValue === 0n)) {
      out.creditPrice = creditPriceValue;
    }
    const creditSaleValue = fromOrd(A.CREDIT_SALES, s.getUint16(20), "CreditSale");
    if (!(creditSaleValue === "unknown")) {
      out.creditSale = creditSaleValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PurchaseHintResult` (1 data words, 2 pointers).
 *
 * @internal
 */
export const PurchaseHintResultCodec: StructCodec<T.PurchaseHintResult> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.hint != null) {
      PurchaseHintCodec.write(s.initStruct(0, 6, 9), v.hint, caps);
    }
    {
      const list = v.records ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PricedRecordCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setBool(1, v.incomplete ?? false);
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      hint: PurchaseHintCodec.read(s.getStruct(0, 6, 9), caps),
      records: s.getStructList(1, 0, 2).map((item) => PricedRecordCodec.read(item, caps)),
      incomplete: s.getBool(1),
    };
  },
};

/**
 * Wire codec for `PricedRecord` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PricedRecordCodec: StructCodec<T.PricedRecord> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.record != null) {
      CatalogHitCodec.write(s.initStruct(0, 9, 21), v.record, caps);
    }
    if (v.hint != null) {
      PurchaseHintCodec.write(s.initStruct(1, 6, 9), v.hint, caps);
    }
  },
  read(s, caps) {
    return {
      record: CatalogHitCodec.read(s.getStruct(0, 9, 21), caps),
      hint: PurchaseHintCodec.read(s.getStruct(1, 6, 9), caps),
    };
  },
};

/**
 * Wire codec for `PurchaseHintReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PurchaseHintReplyCodec: StructCodec<T.PurchaseHintReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PurchaseHintResultCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PurchaseHintReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PurchaseHintResultCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PurchaseHintReply", disc);
    }
  },
};

/**
 * Wire codec for `PurchaseHintsParams` (0 data words, 1 pointers).
 *
 * @internal
 */
export const PurchaseHintsParamsCodec: StructCodec<T.PurchaseHintsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.queries ?? [];
      const items = s.initStructList(0, list.length, 1, 6);
      for (let i = 0; i < items.length; i++) {
        PurchaseHintParamsCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      queries: s.getStructList(0, 1, 6).map((item) => PurchaseHintParamsCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `PurchaseHintsResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const PurchaseHintsResultCodec: StructCodec<T.PurchaseHintsResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        PurchaseHintResultCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 1, 2).map((item) => PurchaseHintResultCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `PurchaseHintsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PurchaseHintsReplyCodec: StructCodec<T.PurchaseHintsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PurchaseHintsResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PurchaseHintsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PurchaseHintsResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PurchaseHintsReply", disc);
    }
  },
};

/**
 * Wire codec for `QualityOffer` (2 data words, 0 pointers).
 *
 * @internal
 */
export const QualityOfferCodec: StructCodec<T.QualityOffer> = {
  dataWords: 2,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.OFFERED_CODECS, v.codec ?? A.OFFERED_CODECS[0]!, "OfferedCodec"));
    s.setUint16(1, ord(A.OFFERED_AAC_PROFILES, v.aacProfile ?? A.OFFERED_AAC_PROFILES[0]!, "OfferedAacProfile"));
    if (v.bitrateKbps !== undefined) {
      s.setUint32(1, v.bitrateKbps ?? 0);
    }
    if (v.sampleRateHz !== undefined) {
      s.setUint32(2, v.sampleRateHz ?? 0);
    }
    if (v.channels !== undefined) {
      s.setUint32(3, v.channels ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.QualityOffer = {
      codec: fromOrd(A.OFFERED_CODECS, s.getUint16(0), "OfferedCodec"),
      aacProfile: fromOrd(A.OFFERED_AAC_PROFILES, s.getUint16(1), "OfferedAacProfile"),
    };
    const bitrateKbpsValue = s.getUint32(1);
    if (!(bitrateKbpsValue === 0)) {
      out.bitrateKbps = bitrateKbpsValue;
    }
    const sampleRateHzValue = s.getUint32(2);
    if (!(sampleRateHzValue === 0)) {
      out.sampleRateHz = sampleRateHzValue;
    }
    const channelsValue = s.getUint32(3);
    if (!(channelsValue === 0)) {
      out.channels = channelsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `QualityOffersParams` (1 data words, 5 pointers).
 *
 * @internal
 */
export const QualityOffersParamsCodec: StructCodec<T.QualityOffersParams> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credentials !== undefined) {
      s.setData(1, v.credentials ?? EMPTY_BYTES);
    }
    if (v.sourceConfig != null) {
      ExtensibleConfigCodec.write(s.initStruct(2, 1, 2), v.sourceConfig, caps);
    }
    s.setTextList(3, v.titleIds ?? []);
    if (v.fetch != null) {
      FetchOptionsCodec.write(s.initStruct(4, 1, 2), v.fetch, caps);
    }
    s.setBool(0, v.refreshKeptElsewhere ?? false);
  },
  read(s, caps) {
    const out: T.QualityOffersParams = {
      accountId: s.getText(0),
      sourceConfig: ExtensibleConfigCodec.read(s.getStruct(2, 1, 2), caps),
      titleIds: s.getTextList(3),
      fetch: FetchOptionsCodec.read(s.getStruct(4, 1, 2), caps),
      refreshKeptElsewhere: s.getBool(0),
    };
    const credentialsValue = s.getData(1);
    if (!(credentialsValue.length === 0)) {
      out.credentials = credentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `TitleQualityOffer` (1 data words, 1 pointers).
 *
 * @internal
 */
export const TitleQualityOfferCodec: StructCodec<T.TitleQualityOffer> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    if (v.offer != null) {
      QualityOfferCodec.write(s.initStruct(0, 2, 0), v.offer, caps);
    }
  },
  read(s, caps) {
    return {
      found: s.getBool(0),
      offer: QualityOfferCodec.read(s.getStruct(0, 2, 0), caps),
    };
  },
};

/**
 * Wire codec for `QualityOffersResult` (0 data words, 2 pointers).
 *
 * @internal
 */
export const QualityOffersResultCodec: StructCodec<T.QualityOffersResult> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.offers ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        TitleQualityOfferCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.refreshedCredentials !== undefined) {
      s.setData(1, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out: T.QualityOffersResult = {
      offers: s.getStructList(0, 1, 1).map((item) => TitleQualityOfferCodec.read(item, caps)),
    };
    const refreshedCredentialsValue = s.getData(1);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `QualityOffersReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const QualityOffersReplyCodec: StructCodec<T.QualityOffersReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          QualityOffersResultCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QualityOffersReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: QualityOffersResultCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("QualityOffersReply", disc);
    }
  },
};

/**
 * Wire codec for `ScanLibraryParams` (1 data words, 0 pointers).
 *
 * @internal
 */
export const ScanLibraryParamsCodec: StructCodec<T.ScanLibraryParams> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.force ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      force: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `AuthenticateUserParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const AuthenticateUserParamsCodec: StructCodec<T.AuthenticateUserParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.username ?? "");
    s.setText(1, v.password ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      username: s.getText(0),
      password: s.getText(1),
    };
  },
};

/**
 * Wire codec for `ExternalUser` (0 data words, 4 pointers).
 *
 * @internal
 */
export const ExternalUserCodec: StructCodec<T.ExternalUser> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.provider ?? "");
    s.setText(1, v.externalUserId ?? "");
    if (v.displayName !== undefined) {
      s.setText(2, v.displayName ?? "");
    }
    if (v.accessToken !== undefined) {
      s.setText(3, v.accessToken ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ExternalUser = {
      provider: s.getText(0),
      externalUserId: s.getText(1),
    };
    const displayNameValue = s.getText(2);
    if (!(displayNameValue === "")) {
      out.displayName = displayNameValue;
    }
    const accessTokenValue = s.getText(3);
    if (!(accessTokenValue === "")) {
      out.accessToken = accessTokenValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ExternalUserReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ExternalUserReplyCodec: StructCodec<T.ExternalUserReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ExternalUserCodec.write(s.initStruct(0, 0, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExternalUserReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ExternalUserCodec.read(s.getStruct(0, 0, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExternalUserReply", disc);
    }
  },
};

/**
 * Wire codec for `EventPollResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventPollResultCodec: StructCodec<T.EventPollResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.users ?? [];
      const items = s.initStructList(0, list.length, 0, 4);
      for (let i = 0; i < items.length; i++) {
        ExternalUserCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      users: s.getStructList(0, 0, 4).map((item) => ExternalUserCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `EventPollReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const EventPollReplyCodec: StructCodec<T.EventPollReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          EventPollResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("EventPollReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: EventPollResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("EventPollReply", disc);
    }
  },
};

/**
 * Wire codec for `ListeningProgress` (6 data words, 6 pointers).
 *
 * @internal
 */
export const ListeningProgressCodec: StructCodec<T.ListeningProgress> = {
  dataWords: 6,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.externalUserId ?? "");
    s.setText(1, v.externalItemId ?? "");
    if (v.identityId !== undefined) {
      s.setInt64(0, v.identityId ?? 0);
    }
    if (v.title !== undefined) {
      s.setText(2, v.title ?? "");
    }
    if (v.authors !== undefined) {
      s.setText(3, v.authors ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(4, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(5, v.isbn ?? "");
    }
    if (v.progress !== undefined) {
      s.setFloat64(1, v.progress ?? 0);
    }
    if (v.currentTimeSeconds !== undefined) {
      s.setFloat64(2, v.currentTimeSeconds ?? 0);
    }
    if (v.durationSeconds !== undefined) {
      s.setFloat64(3, v.durationSeconds ?? 0);
    }
    s.setBool(256, v.isFinished ?? false);
    if (v.lastListenedAtUnixMs !== undefined) {
      s.setUint64(5, BigInt(v.lastListenedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ListeningProgress = {
      externalUserId: s.getText(0),
      externalItemId: s.getText(1),
      isFinished: s.getBool(256),
    };
    const identityIdValue = s.getInt64(0);
    if (!(identityIdValue === 0n)) {
      out.identityId = identityIdValue;
    }
    const titleValue = s.getText(2);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const authorsValue = s.getText(3);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const asinValue = s.getText(4);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(5);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    const progressValue = s.getFloat64(1);
    if (!(progressValue === 0)) {
      out.progress = progressValue;
    }
    const currentTimeSecondsValue = s.getFloat64(2);
    if (!(currentTimeSecondsValue === 0)) {
      out.currentTimeSeconds = currentTimeSecondsValue;
    }
    const durationSecondsValue = s.getFloat64(3);
    if (!(durationSecondsValue === 0)) {
      out.durationSeconds = durationSecondsValue;
    }
    const lastListenedAtUnixMsValue = Number(s.getUint64(5));
    if (!(lastListenedAtUnixMsValue === 0)) {
      out.lastListenedAtUnixMs = lastListenedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `SyncListeningResult` (0 data words, 1 pointers).
 *
 * @internal
 */
export const SyncListeningResultCodec: StructCodec<T.SyncListeningResult> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.items ?? [];
      const items = s.initStructList(0, list.length, 6, 6);
      for (let i = 0; i < items.length; i++) {
        ListeningProgressCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      items: s.getStructList(0, 6, 6).map((item) => ListeningProgressCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SyncListeningReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SyncListeningReplyCodec: StructCodec<T.SyncListeningReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SyncListeningResultCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SyncListeningReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SyncListeningResultCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SyncListeningReply", disc);
    }
  },
};

/**
 * Wire codec for `PluginEvent` (2 data words, 5 pointers).
 *
 * @internal
 */
export const PluginEventCodec: StructCodec<T.PluginEvent> = {
  dataWords: 2,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.eventType ?? "");
    s.setUint32(0, v.schemaVersion ?? 0);
    s.setText(1, v.deduplicationKey ?? "");
    s.setData(2, v.payload ?? EMPTY_BYTES);
    s.setUint64(1, BigInt(v.occurredAtUnixMs ?? 0));
    s.setText(3, v.correlationId ?? "");
    s.setText(4, v.causationId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      eventType: s.getText(0),
      schemaVersion: s.getUint32(0),
      deduplicationKey: s.getText(1),
      payload: s.getData(2),
      occurredAtUnixMs: Number(s.getUint64(1)),
      correlationId: s.getText(3),
      causationId: s.getText(4),
    };
  },
};

/**
 * Wire codec for `PublishOk` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PublishOkCodec: StructCodec<T.PublishOk> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.eventId ?? "");
    s.setBool(0, v.duplicate ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      eventId: s.getText(0),
      duplicate: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `PublishReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PublishReplyCodec: StructCodec<T.PublishReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PublishOkCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PublishReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PublishOkCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PublishReply", disc);
    }
  },
};

/**
 * Wire codec for `Invocation` (2 data words, 4 pointers).
 *
 * @internal
 */
export const InvocationCodec: StructCodec<T.Invocation> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setText(1, v.accountId ?? "");
    s.setUint64(0, BigInt(v.deadlineUnixMs ?? 0));
    s.setText(2, v.correlationId ?? "");
    s.setText(3, v.causationId ?? "");
    s.setUint16(4, ord(A.INVOCATION_PURPOSES, v.purpose ?? A.INVOCATION_PURPOSES[0]!, "InvocationPurpose"));
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
      accountId: s.getText(1),
      deadlineUnixMs: Number(s.getUint64(0)),
      correlationId: s.getText(2),
      causationId: s.getText(3),
      purpose: fromOrd(A.INVOCATION_PURPOSES, s.getUint16(4), "InvocationPurpose"),
    };
  },
};

/**
 * Wire codec for `QueueMessage` (2 data words, 4 pointers).
 *
 * @internal
 */
export const QueueMessageCodec: StructCodec<T.QueueMessage> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setUint64(0, BigInt(v.timestampUnixMs ?? 0));
    s.setData(1, v.body ?? EMPTY_BYTES);
    s.setText(2, v.contentType ?? "");
    s.setUint32(2, v.attempts ?? 0);
    s.setText(3, v.source ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
      timestampUnixMs: Number(s.getUint64(0)),
      body: s.getData(1),
      contentType: s.getText(2),
      attempts: s.getUint32(2),
      source: s.getText(3),
    };
  },
};

/**
 * Wire codec for `QueueBatch` (0 data words, 2 pointers).
 *
 * @internal
 */
export const QueueBatchCodec: StructCodec<T.QueueBatch> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.queue ?? "");
    {
      const list = v.messages ?? [];
      const items = s.initStructList(1, list.length, 2, 4);
      for (let i = 0; i < items.length; i++) {
        QueueMessageCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      queue: s.getText(0),
      messages: s.getStructList(1, 2, 4).map((item) => QueueMessageCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `QueueRetry` (1 data words, 1 pointers).
 *
 * @internal
 */
export const QueueRetryCodec: StructCodec<T.QueueRetry> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.delaySeconds ?? 0);
    s.setText(0, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      delaySeconds: s.getUint32(0),
      reason: s.getText(0),
    };
  },
};

/**
 * Wire codec for `QueueResult` (1 data words, 1 pointers).
 *
 * @internal
 */
export const QueueResultCodec: StructCodec<T.QueueResult> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ack":
        s.setUint16(0, 0);
        break;
      case "retry":
        s.setUint16(0, 1);
        if (v.value != null) {
          QueueRetryCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QueueResult", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ack" };
      case 1:
        return { kind: "retry", value: QueueRetryCodec.read(s.getStruct(0, 1, 1), caps) };
      default:
        throw unknownUnion("QueueResult", disc);
    }
  },
};

/**
 * Wire codec for `QueueBatchOk` (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueBatchOkCodec: StructCodec<T.QueueBatchOk> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.results ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        QueueResultCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      results: s.getStructList(0, 1, 1).map((item) => QueueResultCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `QueueBatchReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const QueueBatchReplyCodec: StructCodec<T.QueueBatchReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          QueueBatchOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QueueBatchReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: QueueBatchOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("QueueBatchReply", disc);
    }
  },
};

/**
 * Wire codec for `QueueSendMessage` (1 data words, 2 pointers).
 *
 * @internal
 */
export const QueueSendMessageCodec: StructCodec<T.QueueSendMessage> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.body ?? EMPTY_BYTES);
    s.setText(1, v.contentType ?? "");
    s.setUint32(0, v.delaySeconds ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      body: s.getData(0),
      contentType: s.getText(1),
      delaySeconds: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `QueueSendOk` (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueSendOkCodec: StructCodec<T.QueueSendOk> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.messageIds ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      messageIds: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for `QueueSendReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const QueueSendReplyCodec: StructCodec<T.QueueSendReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          QueueSendOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("QueueSendReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: QueueSendOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("QueueSendReply", disc);
    }
  },
};

/**
 * Wire codec for `KvPutOptions` (2 data words, 1 pointers).
 *
 * @internal
 */
export const KvPutOptionsCodec: StructCodec<T.KvPutOptions> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.expirationUnixMs ?? 0));
    s.setUint64(1, BigInt(v.expirationTtlSeconds ?? 0));
    s.setText(0, v.metadata ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      expirationUnixMs: Number(s.getUint64(0)),
      expirationTtlSeconds: Number(s.getUint64(1)),
      metadata: s.getText(0),
    };
  },
};

/**
 * Wire codec for `KvGetOk` (2 data words, 2 pointers).
 *
 * @internal
 */
export const KvGetOkCodec: StructCodec<T.KvGetOk> = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.found ?? false);
    s.setData(0, v.value ?? EMPTY_BYTES);
    s.setText(1, v.metadata ?? "");
    s.setUint64(1, BigInt(v.expirationUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      found: s.getBool(0),
      value: s.getData(0),
      metadata: s.getText(1),
      expirationUnixMs: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `KvGetReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const KvGetReplyCodec: StructCodec<T.KvGetReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          KvGetOkCodec.write(s.initStruct(0, 2, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("KvGetReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: KvGetOkCodec.read(s.getStruct(0, 2, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("KvGetReply", disc);
    }
  },
};

/**
 * Wire codec for `KvPutOk` (1 data words, 0 pointers).
 *
 * @internal
 */
export const KvPutOkCodec: StructCodec<T.KvPutOk> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.expirationUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      expirationUnixMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `KvDeleteOk` (1 data words, 0 pointers).
 *
 * @internal
 */
export const KvDeleteOkCodec: StructCodec<T.KvDeleteOk> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.existed ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      existed: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `KvPutReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const KvPutReplyCodec: StructCodec<T.KvPutReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          KvPutOkCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("KvPutReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: KvPutOkCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("KvPutReply", disc);
    }
  },
};

/**
 * Wire codec for `KvDeleteReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const KvDeleteReplyCodec: StructCodec<T.KvDeleteReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          KvDeleteOkCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("KvDeleteReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: KvDeleteOkCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("KvDeleteReply", disc);
    }
  },
};

/**
 * Wire codec for `KvListOptions` (1 data words, 2 pointers).
 *
 * @internal
 */
export const KvListOptionsCodec: StructCodec<T.KvListOptions> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.prefix ?? "");
    s.setText(1, v.cursor ?? "");
    s.setUint32(0, v.limit ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      prefix: s.getText(0),
      cursor: s.getText(1),
      limit: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `KvListKey` (1 data words, 2 pointers).
 *
 * @internal
 */
export const KvListKeyCodec: StructCodec<T.KvListKey> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.metadata ?? "");
    s.setUint64(0, BigInt(v.expirationUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      metadata: s.getText(1),
      expirationUnixMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `KvListOk` (1 data words, 2 pointers).
 *
 * @internal
 */
export const KvListOkCodec: StructCodec<T.KvListOk> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.keys ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        KvListKeyCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setBool(0, v.listComplete ?? false);
    s.setText(1, v.cursor ?? "");
  },
  read(s, caps) {
    return {
      keys: s.getStructList(0, 1, 2).map((item) => KvListKeyCodec.read(item, caps)),
      listComplete: s.getBool(0),
      cursor: s.getText(1),
    };
  },
};

/**
 * Wire codec for `KvListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const KvListReplyCodec: StructCodec<T.KvListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          KvListOkCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("KvListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: KvListOkCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("KvListReply", disc);
    }
  },
};

/**
 * Wire codec for `ScheduledController` (3 data words, 2 pointers).
 *
 * @internal
 */
export const ScheduledControllerCodec: StructCodec<T.ScheduledController> = {
  dataWords: 3,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.cron ?? "");
    s.setUint64(0, BigInt(v.scheduledTime ?? 0));
    s.setText(1, v.fireId ?? "");
    s.setUint32(2, v.attempt ?? 0);
    s.setUint64(2, BigInt(v.deadlineUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      cron: s.getText(0),
      scheduledTime: Number(s.getUint64(0)),
      fireId: s.getText(1),
      attempt: s.getUint32(2),
      deadlineUnixMs: Number(s.getUint64(2)),
    };
  },
};

/**
 * Wire codec for `MetadataLookupParams` (1 data words, 3 pointers).
 *
 * @internal
 */
export const MetadataLookupParamsCodec: StructCodec<T.MetadataLookupParams> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.marketplace !== undefined) {
      s.setText(1, v.marketplace ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    const out: T.MetadataLookupParams = {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps),
    };
    const marketplaceValue = s.getText(1);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataSearchParams` (1 data words, 5 pointers).
 *
 * @internal
 */
export const MetadataSearchParamsCodec: StructCodec<T.MetadataSearchParams> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.title ?? "");
    if (v.author !== undefined) {
      s.setText(1, v.author ?? "");
    }
    if (v.language !== undefined) {
      s.setText(2, v.language ?? "");
    }
    if (v.marketplace !== undefined) {
      s.setText(3, v.marketplace ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(4, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    const out: T.MetadataSearchParams = {
      title: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(4, 1, 2), caps),
    };
    const authorValue = s.getText(1);
    if (!(authorValue === "")) {
      out.author = authorValue;
    }
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const marketplaceValue = s.getText(3);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataChaptersParams` (0 data words, 3 pointers).
 *
 * @internal
 */
export const MetadataChaptersParamsCodec: StructCodec<T.MetadataChaptersParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.marketplace !== undefined) {
      s.setText(1, v.marketplace ?? "");
    }
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    const out: T.MetadataChaptersParams = {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps),
    };
    const marketplaceValue = s.getText(1);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataRecord` (3 data words, 12 pointers).
 *
 * @internal
 */
export const MetadataRecordCodec: StructCodec<T.MetadataRecord> = {
  dataWords: 3,
  pointerCount: 12,
  write(s, v, caps) {
    s.setText(0, v.title ?? "");
    if (v.subtitle !== undefined) {
      s.setText(1, v.subtitle ?? "");
    }
    if (v.description !== undefined) {
      s.setText(2, v.description ?? "");
    }
    if (v.coverUrl !== undefined) {
      s.setText(3, v.coverUrl ?? "");
    }
    if (v.url !== undefined) {
      s.setText(4, v.url ?? "");
    }
    if (v.publisher !== undefined) {
      s.setText(5, v.publisher ?? "");
    }
    if (v.lengthMinutes !== undefined) {
      s.setUint32(0, v.lengthMinutes ?? 0);
    }
    if (v.publishedAt !== undefined) {
      s.setText(6, v.publishedAt ?? "");
    }
    {
      const list = v.genres ?? [];
      const items = s.initStructList(7, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        GenreLabelCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.language !== undefined) {
      s.setText(8, v.language ?? "");
    }
    s.setUint16(2, ord(A.ABRIDGEMENTS, v.abridgement ?? A.ABRIDGEMENTS[0]!, "Abridgement"));
    s.setUint16(3, ord(A.WORK_KINDS, v.workKind ?? A.WORK_KINDS[0]!, "WorkKind"));
    s.setUint16(4, ord(A.EXPRESSION_KINDS, v.expressionKind ?? A.EXPRESSION_KINDS[0]!, "ExpressionKind"));
    s.setUint16(5, ord(A.MEDIA_KINDS, v.mediaKind ?? A.MEDIA_KINDS[0]!, "MediaKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(9, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(10, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(11, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.ratingOverall !== undefined) {
      s.setFloat64(2, v.ratingOverall ?? 0);
    }
    if (v.ratingCount !== undefined) {
      s.setUint32(3, v.ratingCount ?? 0);
    }
  },
  read(s, caps) {
    const out: T.MetadataRecord = {
      title: s.getText(0),
      genres: s.getStructList(7, 0, 1).map((item) => GenreLabelCodec.read(item, caps)),
      abridgement: fromOrd(A.ABRIDGEMENTS, s.getUint16(2), "Abridgement"),
      workKind: fromOrd(A.WORK_KINDS, s.getUint16(3), "WorkKind"),
      expressionKind: fromOrd(A.EXPRESSION_KINDS, s.getUint16(4), "ExpressionKind"),
      mediaKind: fromOrd(A.MEDIA_KINDS, s.getUint16(5), "MediaKind"),
      identifiers: s.getStructList(9, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(10, 1, 2).map((item) => CreditCodec.read(item, caps)),
      seriesEntries: s.getStructList(11, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
    };
    const subtitleValue = s.getText(1);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const descriptionValue = s.getText(2);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const coverUrlValue = s.getText(3);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    const urlValue = s.getText(4);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const publisherValue = s.getText(5);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const lengthMinutesValue = s.getUint32(0);
    if (!(lengthMinutesValue === 0)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const publishedAtValue = s.getText(6);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const languageValue = s.getText(8);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const ratingOverallValue = s.getFloat64(2);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingCountValue = s.getUint32(3);
    if (!(ratingCountValue === 0)) {
      out.ratingCount = ratingCountValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataRecords` (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataRecordsCodec: StructCodec<T.MetadataRecords> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.records ?? [];
      const items = s.initStructList(0, list.length, 3, 12);
      for (let i = 0; i < items.length; i++) {
        MetadataRecordCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      records: s.getStructList(0, 3, 12).map((item) => MetadataRecordCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `MetadataRecordsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataRecordsReplyCodec: StructCodec<T.MetadataRecordsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataRecordsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataRecordsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataRecordsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataRecordsReply", disc);
    }
  },
};

/**
 * Wire codec for `MetadataChapter` (3 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataChapterCodec: StructCodec<T.MetadataChapter> = {
  dataWords: 3,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.title ?? "");
    s.setUint64(0, BigInt(v.startMs ?? 0));
    if (v.lengthMs !== undefined) {
      s.setUint64(1, BigInt(v.lengthMs ?? 0));
    }
    s.setUint32(4, v.depth ?? 0);
  },
  read(s, caps) {
    void caps;
    const out: T.MetadataChapter = {
      title: s.getText(0),
      startMs: Number(s.getUint64(0)),
      depth: s.getUint32(4),
    };
    const lengthMsValue = Number(s.getUint64(1));
    if (!(lengthMsValue === 0)) {
      out.lengthMs = lengthMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataChapters` (4 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataChaptersCodec: StructCodec<T.MetadataChapters> = {
  dataWords: 4,
  pointerCount: 1,
  write(s, v, caps) {
    s.setBool(0, v.found ?? false);
    {
      const list = v.chapters ?? [];
      const items = s.initStructList(0, list.length, 3, 1);
      for (let i = 0; i < items.length; i++) {
        MetadataChapterCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.brandIntroMs !== undefined) {
      s.setUint64(1, BigInt(v.brandIntroMs ?? 0));
    }
    if (v.brandOutroMs !== undefined) {
      s.setUint64(2, BigInt(v.brandOutroMs ?? 0));
    }
    if (v.runtimeMs !== undefined) {
      s.setUint64(3, BigInt(v.runtimeMs ?? 0));
    }
    s.setBool(1, v.accurate ?? false);
  },
  read(s, caps) {
    const out: T.MetadataChapters = {
      found: s.getBool(0),
      chapters: s.getStructList(0, 3, 1).map((item) => MetadataChapterCodec.read(item, caps)),
      accurate: s.getBool(1),
    };
    const brandIntroMsValue = Number(s.getUint64(1));
    if (!(brandIntroMsValue === 0)) {
      out.brandIntroMs = brandIntroMsValue;
    }
    const brandOutroMsValue = Number(s.getUint64(2));
    if (!(brandOutroMsValue === 0)) {
      out.brandOutroMs = brandOutroMsValue;
    }
    const runtimeMsValue = Number(s.getUint64(3));
    if (!(runtimeMsValue === 0)) {
      out.runtimeMs = runtimeMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataChaptersReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataChaptersReplyCodec: StructCodec<T.MetadataChaptersReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataChaptersCodec.write(s.initStruct(0, 4, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataChaptersReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataChaptersCodec.read(s.getStruct(0, 4, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataChaptersReply", disc);
    }
  },
};

/**
 * Wire codec for `MetadataEditionsParams` (0 data words, 3 pointers).
 *
 * @internal
 */
export const MetadataEditionsParamsCodec: StructCodec<T.MetadataEditionsParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint16List(1, (v.mediaKinds ?? []).map((v) => ord(A.MEDIA_KINDS, v, "MediaKind")));
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(2, 1, 2), v.credential, caps);
    }
  },
  read(s, caps) {
    return {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      mediaKinds: s.getUint16List(1).map((v) => fromOrd(A.MEDIA_KINDS, v, "MediaKind")),
      credential: AccountCredentialCodec.read(s.getStruct(2, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for `MetadataEditionGroup` (0 data words, 4 pointers).
 *
 * @internal
 */
export const MetadataEditionGroupCodec: StructCodec<T.MetadataEditionGroup> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    if (v.identifier != null) {
      IdentifierCodec.write(s.initStruct(0, 1, 2), v.identifier, caps);
    }
    {
      const list = v.workIdentifiers ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.editions ?? [];
      const items = s.initStructList(2, list.length, 3, 12);
      for (let i = 0; i < items.length; i++) {
        MetadataRecordCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.otherIdentifiers ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      identifier: IdentifierCodec.read(s.getStruct(0, 1, 2), caps),
      workIdentifiers: s.getStructList(1, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      editions: s.getStructList(2, 3, 12).map((item) => MetadataRecordCodec.read(item, caps)),
      otherIdentifiers: s.getStructList(3, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `MetadataEditions` (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataEditionsCodec: StructCodec<T.MetadataEditions> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.groups ?? [];
      const items = s.initStructList(0, list.length, 0, 4);
      for (let i = 0; i < items.length; i++) {
        MetadataEditionGroupCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      groups: s.getStructList(0, 0, 4).map((item) => MetadataEditionGroupCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `MetadataEditionsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataEditionsReplyCodec: StructCodec<T.MetadataEditionsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataEditionsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataEditionsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataEditionsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataEditionsReply", disc);
    }
  },
};

/**
 * Wire codec for `MetadataPassagesParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const MetadataPassagesParamsCodec: StructCodec<T.MetadataPassagesParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(1, v.languages ?? []);
  },
  read(s, caps) {
    return {
      identifiers: s.getStructList(0, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      languages: s.getTextList(1),
    };
  },
};

/**
 * Wire codec for `MetadataPassage` (1 data words, 6 pointers).
 *
 * @internal
 */
export const MetadataPassageCodec: StructCodec<T.MetadataPassage> = {
  dataWords: 1,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.PASSAGE_KINDS, v.kind ?? A.PASSAGE_KINDS[0]!, "PassageKind"));
    s.setText(0, v.language ?? "");
    s.setText(1, v.text ?? "");
    s.setText(2, v.sourceUrl ?? "");
    s.setText(3, v.revision ?? "");
    s.setText(4, v.licence ?? "");
    s.setText(5, v.title ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(A.PASSAGE_KINDS, s.getUint16(0), "PassageKind"),
      language: s.getText(0),
      text: s.getText(1),
      sourceUrl: s.getText(2),
      revision: s.getText(3),
      licence: s.getText(4),
      title: s.getText(5),
    };
  },
};

/**
 * Wire codec for `MetadataPassages` (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataPassagesCodec: StructCodec<T.MetadataPassages> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.passages ?? [];
      const items = s.initStructList(0, list.length, 1, 6);
      for (let i = 0; i < items.length; i++) {
        MetadataPassageCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      passages: s.getStructList(0, 1, 6).map((item) => MetadataPassageCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `MetadataPassagesReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataPassagesReplyCodec: StructCodec<T.MetadataPassagesReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataPassagesCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataPassagesReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataPassagesCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataPassagesReply", disc);
    }
  },
};

/**
 * Wire codec for `PersonId` (0 data words, 3 pointers).
 *
 * @internal
 */
export const PersonIdCodec: StructCodec<T.PersonId> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.source ?? "");
    s.setText(1, v.value ?? "");
    if (v.marketplace !== undefined) {
      s.setText(2, v.marketplace ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PersonId = {
      source: s.getText(0),
      value: s.getText(1),
    };
    const marketplaceValue = s.getText(2);
    if (!(marketplaceValue === "")) {
      out.marketplace = marketplaceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataPersonParams` (0 data words, 5 pointers).
 *
 * @internal
 */
export const MetadataPersonParamsCodec: StructCodec<T.MetadataPersonParams> = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setUint16List(1, (v.roles ?? []).map((v) => ord(A.CREDIT_ROLES, v, "CreditRole")));
    {
      const list = v.ids ?? [];
      const items = s.initStructList(2, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        PersonIdCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.workIdentifiers ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(4, v.languages ?? []);
  },
  read(s, caps) {
    return {
      name: s.getText(0),
      roles: s.getUint16List(1).map((v) => fromOrd(A.CREDIT_ROLES, v, "CreditRole")),
      ids: s.getStructList(2, 0, 3).map((item) => PersonIdCodec.read(item, caps)),
      workIdentifiers: s.getStructList(3, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      languages: s.getTextList(4),
    };
  },
};

/**
 * Wire codec for `PersonBiography` (0 data words, 6 pointers).
 *
 * @internal
 */
export const PersonBiographyCodec: StructCodec<T.PersonBiography> = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.language ?? "");
    s.setText(1, v.text ?? "");
    s.setText(2, v.sourceName ?? "");
    if (v.sourceUrl !== undefined) {
      s.setText(3, v.sourceUrl ?? "");
    }
    if (v.revision !== undefined) {
      s.setText(4, v.revision ?? "");
    }
    if (v.licence !== undefined) {
      s.setText(5, v.licence ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PersonBiography = {
      language: s.getText(0),
      text: s.getText(1),
      sourceName: s.getText(2),
    };
    const sourceUrlValue = s.getText(3);
    if (!(sourceUrlValue === "")) {
      out.sourceUrl = sourceUrlValue;
    }
    const revisionValue = s.getText(4);
    if (!(revisionValue === "")) {
      out.revision = revisionValue;
    }
    const licenceValue = s.getText(5);
    if (!(licenceValue === "")) {
      out.licence = licenceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PersonPicture` (0 data words, 5 pointers).
 *
 * @internal
 */
export const PersonPictureCodec: StructCodec<T.PersonPicture> = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.imageUrl ?? "");
    s.setText(1, v.sourceName ?? "");
    if (v.sourceUrl !== undefined) {
      s.setText(2, v.sourceUrl ?? "");
    }
    if (v.credit !== undefined) {
      s.setText(3, v.credit ?? "");
    }
    if (v.licence !== undefined) {
      s.setText(4, v.licence ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PersonPicture = {
      imageUrl: s.getText(0),
      sourceName: s.getText(1),
    };
    const sourceUrlValue = s.getText(2);
    if (!(sourceUrlValue === "")) {
      out.sourceUrl = sourceUrlValue;
    }
    const creditValue = s.getText(3);
    if (!(creditValue === "")) {
      out.credit = creditValue;
    }
    const licenceValue = s.getText(4);
    if (!(licenceValue === "")) {
      out.licence = licenceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataPerson` (0 data words, 2 pointers).
 *
 * @internal
 */
export const MetadataPersonCodec: StructCodec<T.MetadataPerson> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.biographies ?? [];
      const items = s.initStructList(0, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        PersonBiographyCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.pictures ?? [];
      const items = s.initStructList(1, list.length, 0, 5);
      for (let i = 0; i < items.length; i++) {
        PersonPictureCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      biographies: s.getStructList(0, 0, 6).map((item) => PersonBiographyCodec.read(item, caps)),
      pictures: s.getStructList(1, 0, 5).map((item) => PersonPictureCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `MetadataPersonReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataPersonReplyCodec: StructCodec<T.MetadataPersonReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataPersonCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataPersonReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataPersonCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataPersonReply", disc);
    }
  },
};

/**
 * Wire codec for `MediaDownloadParams` (3 data words, 2 pointers).
 *
 * @internal
 */
export const MediaDownloadParamsCodec: StructCodec<T.MediaDownloadParams> = {
  dataWords: 3,
  pointerCount: 2,
  write(s, v, caps) {
    s.setTextList(0, v.urls ?? []);
    s.setUint32(0, v.maxBytes ?? 0);
    {
      const list = v.conditions ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        DownloadConditionCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint16(2, ord(A.REMOTE_MEDIAS, v.media ?? A.REMOTE_MEDIAS[0]!, "RemoteMedia"));
    s.setUint64(1, BigInt(v.rangeStart ?? 0));
    s.setUint32(4, v.rangeLength ?? 0);
  },
  read(s, caps) {
    return {
      urls: s.getTextList(0),
      maxBytes: s.getUint32(0),
      conditions: s.getStructList(1, 0, 2).map((item) => DownloadConditionCodec.read(item, caps)),
      media: fromOrd(A.REMOTE_MEDIAS, s.getUint16(2), "RemoteMedia"),
      rangeStart: Number(s.getUint64(1)),
      rangeLength: s.getUint32(4),
    };
  },
};

/**
 * Wire codec for `DownloadCondition` (0 data words, 2 pointers).
 *
 * @internal
 */
export const DownloadConditionCodec: StructCodec<T.DownloadCondition> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    if (v.ifNoneMatch !== undefined) {
      s.setText(0, v.ifNoneMatch ?? "");
    }
    if (v.ifModifiedSince !== undefined) {
      s.setText(1, v.ifModifiedSince ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.DownloadCondition = {
    };
    const ifNoneMatchValue = s.getText(0);
    if (!(ifNoneMatchValue === "")) {
      out.ifNoneMatch = ifNoneMatchValue;
    }
    const ifModifiedSinceValue = s.getText(1);
    if (!(ifModifiedSinceValue === "")) {
      out.ifModifiedSince = ifModifiedSinceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DownloadResult` (2 data words, 9 pointers).
 *
 * @internal
 */
export const DownloadResultCodec: StructCodec<T.DownloadResult> = {
  dataWords: 2,
  pointerCount: 9,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.url ?? "");
    s.setBool(0, v.stored ?? false);
    if (v.contentType !== undefined) {
      s.setText(1, v.contentType ?? "");
    }
    if (v.error !== undefined) {
      s.setText(2, v.error ?? "");
    }
    s.setBool(1, v.notModified ?? false);
    if (v.etag !== undefined) {
      s.setText(3, v.etag ?? "");
    }
    if (v.lastModified !== undefined) {
      s.setText(4, v.lastModified ?? "");
    }
    if (v.cacheControl !== undefined) {
      s.setText(5, v.cacheControl ?? "");
    }
    if (v.expires !== undefined) {
      s.setText(6, v.expires ?? "");
    }
    if (v.date !== undefined) {
      s.setText(7, v.date ?? "");
    }
    if (v.age !== undefined) {
      s.setText(8, v.age ?? "");
    }
    if (v.status !== undefined) {
      s.setUint16(1, v.status ?? 0);
    }
    if (v.completeLength !== undefined) {
      s.setUint64(1, BigInt(v.completeLength ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out: T.DownloadResult = {
      url: s.getText(0),
      stored: s.getBool(0),
      notModified: s.getBool(1),
    };
    const contentTypeValue = s.getText(1);
    if (!(contentTypeValue === "")) {
      out.contentType = contentTypeValue;
    }
    const errorValue = s.getText(2);
    if (!(errorValue === "")) {
      out.error = errorValue;
    }
    const etagValue = s.getText(3);
    if (!(etagValue === "")) {
      out.etag = etagValue;
    }
    const lastModifiedValue = s.getText(4);
    if (!(lastModifiedValue === "")) {
      out.lastModified = lastModifiedValue;
    }
    const cacheControlValue = s.getText(5);
    if (!(cacheControlValue === "")) {
      out.cacheControl = cacheControlValue;
    }
    const expiresValue = s.getText(6);
    if (!(expiresValue === "")) {
      out.expires = expiresValue;
    }
    const dateValue = s.getText(7);
    if (!(dateValue === "")) {
      out.date = dateValue;
    }
    const ageValue = s.getText(8);
    if (!(ageValue === "")) {
      out.age = ageValue;
    }
    const statusValue = s.getUint16(1);
    if (!(statusValue === 0)) {
      out.status = statusValue;
    }
    const completeLengthValue = Number(s.getUint64(1));
    if (!(completeLengthValue === 0)) {
      out.completeLength = completeLengthValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DownloadResults` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DownloadResultsCodec: StructCodec<T.DownloadResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.downloads ?? [];
      const items = s.initStructList(0, list.length, 2, 9);
      for (let i = 0; i < items.length; i++) {
        DownloadResultCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      downloads: s.getStructList(0, 2, 9).map((item) => DownloadResultCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `DownloadResultsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DownloadResultsReplyCodec: StructCodec<T.DownloadResultsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DownloadResultsCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DownloadResultsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DownloadResultsCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DownloadResultsReply", disc);
    }
  },
};

/**
 * Wire codec for `MetadataFileRecord` (2 data words, 14 pointers).
 *
 * @internal
 */
export const MetadataFileRecordCodec: StructCodec<T.MetadataFileRecord> = {
  dataWords: 2,
  pointerCount: 14,
  write(s, v, caps) {
    s.setUint16List(0, (v.present ?? []).map((v) => ord(A.METADATA_FIELDS, v, "MetadataField")));
    if (v.title !== undefined) {
      s.setText(1, v.title ?? "");
    }
    if (v.subtitle !== undefined) {
      s.setText(2, v.subtitle ?? "");
    }
    if (v.description !== undefined) {
      s.setText(3, v.description ?? "");
    }
    if (v.publisher !== undefined) {
      s.setText(4, v.publisher ?? "");
    }
    if (v.publishedAt !== undefined) {
      s.setText(5, v.publishedAt ?? "");
    }
    if (v.language !== undefined) {
      s.setText(6, v.language ?? "");
    }
    s.setTextList(7, v.genres ?? []);
    s.setTextList(8, v.tags ?? []);
    s.setUint16(0, ord(A.ABRIDGEMENTS, v.abridgement ?? A.ABRIDGEMENTS[0]!, "Abridgement"));
    s.setUint16(1, ord(A.EXPRESSION_KINDS, v.expressionKind ?? A.EXPRESSION_KINDS[0]!, "ExpressionKind"));
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(9, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.credits ?? [];
      const items = s.initStructList(10, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        CreditCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint16List(11, (v.creditRoles ?? []).map((v) => ord(A.CREDIT_ROLES, v, "CreditRole")));
    {
      const list = v.seriesEntries ?? [];
      const items = s.initStructList(12, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.chapters ?? [];
      const items = s.initStructList(13, list.length, 3, 1);
      for (let i = 0; i < items.length; i++) {
        MetadataChapterCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.durationMs !== undefined) {
      s.setUint64(1, BigInt(v.durationMs ?? 0));
    }
    s.setUint16(2, ord(A.EXPLICITNESSS, v.explicitness ?? A.EXPLICITNESSS[0]!, "Explicitness"));
  },
  read(s, caps) {
    const out: T.MetadataFileRecord = {
      present: s.getUint16List(0).map((v) => fromOrd(A.METADATA_FIELDS, v, "MetadataField")),
      genres: s.getTextList(7),
      tags: s.getTextList(8),
      abridgement: fromOrd(A.ABRIDGEMENTS, s.getUint16(0), "Abridgement"),
      expressionKind: fromOrd(A.EXPRESSION_KINDS, s.getUint16(1), "ExpressionKind"),
      identifiers: s.getStructList(9, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      credits: s.getStructList(10, 1, 2).map((item) => CreditCodec.read(item, caps)),
      creditRoles: s.getUint16List(11).map((v) => fromOrd(A.CREDIT_ROLES, v, "CreditRole")),
      seriesEntries: s.getStructList(12, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      chapters: s.getStructList(13, 3, 1).map((item) => MetadataChapterCodec.read(item, caps)),
      explicitness: fromOrd(A.EXPLICITNESSS, s.getUint16(2), "Explicitness"),
    };
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const subtitleValue = s.getText(2);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const descriptionValue = s.getText(3);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const publisherValue = s.getText(4);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const publishedAtValue = s.getText(5);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const languageValue = s.getText(6);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const durationMsValue = Number(s.getUint64(1));
    if (!(durationMsValue === 0)) {
      out.durationMs = durationMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MetadataFileParseParams` (0 data words, 3 pointers).
 *
 * @internal
 */
export const MetadataFileParseParamsCodec: StructCodec<T.MetadataFileParseParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.dialect ?? "");
    s.setText(1, v.fileName ?? "");
    s.setData(2, v.bytes ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      dialect: s.getText(0),
      fileName: s.getText(1),
      bytes: s.getData(2),
    };
  },
};

/**
 * Wire codec for `MetadataFileParsed` (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFileParsedCodec: StructCodec<T.MetadataFileParsed> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.record != null) {
      MetadataFileRecordCodec.write(s.initStruct(0, 2, 14), v.record, caps);
    }
  },
  read(s, caps) {
    return {
      record: MetadataFileRecordCodec.read(s.getStruct(0, 2, 14), caps),
    };
  },
};

/**
 * Wire codec for `MetadataFileParseReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFileParseReplyCodec: StructCodec<T.MetadataFileParseReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataFileParsedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataFileParseReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataFileParsedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataFileParseReply", disc);
    }
  },
};

/**
 * Wire codec for `MetadataAudioFile` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataAudioFileCodec: StructCodec<T.MetadataAudioFile> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint64(0, BigInt(v.durationMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      durationMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `MetadataFileRenderParams` (0 data words, 5 pointers).
 *
 * @internal
 */
export const MetadataFileRenderParamsCodec: StructCodec<T.MetadataFileRenderParams> = {
  dataWords: 0,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.dialect ?? "");
    if (v.record != null) {
      MetadataFileRecordCodec.write(s.initStruct(1, 2, 14), v.record, caps);
    }
    s.setUint16List(2, (v.fields ?? []).map((v) => ord(A.METADATA_FIELDS, v, "MetadataField")));
    s.setData(3, v.existing ?? EMPTY_BYTES);
    {
      const list = v.audioFiles ?? [];
      const items = s.initStructList(4, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        MetadataAudioFileCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      dialect: s.getText(0),
      record: MetadataFileRecordCodec.read(s.getStruct(1, 2, 14), caps),
      fields: s.getUint16List(2).map((v) => fromOrd(A.METADATA_FIELDS, v, "MetadataField")),
      existing: s.getData(3),
      audioFiles: s.getStructList(4, 1, 1).map((item) => MetadataAudioFileCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `MetadataFileRendered` (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFileRenderedCodec: StructCodec<T.MetadataFileRendered> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.bytes ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      bytes: s.getData(0),
    };
  },
};

/**
 * Wire codec for `MetadataFileRenderReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFileRenderReplyCodec: StructCodec<T.MetadataFileRenderReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          MetadataFileRenderedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("MetadataFileRenderReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: MetadataFileRenderedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("MetadataFileRenderReply", disc);
    }
  },
};

/**
 * Wire codec for `NotificationField` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NotificationFieldCodec: StructCodec<T.NotificationField> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `NotificationMessage` (1 data words, 12 pointers).
 *
 * @internal
 */
export const NotificationMessageCodec: StructCodec<T.NotificationMessage> = {
  dataWords: 1,
  pointerCount: 12,
  write(s, v, caps) {
    s.setText(0, v.notificationId ?? "");
    s.setText(1, v.notificationType ?? "");
    s.setUint16(0, ord(A.NOTIFICATION_SEVERITYS, v.severity ?? A.NOTIFICATION_SEVERITYS[0]!, "NotificationSeverity"));
    s.setText(2, v.title ?? "");
    s.setText(3, v.text ?? "");
    if (v.markdown !== undefined) {
      s.setText(4, v.markdown ?? "");
    }
    if (v.html !== undefined) {
      s.setText(5, v.html ?? "");
    }
    if (v.link !== undefined) {
      s.setText(6, v.link ?? "");
    }
    {
      const list = v.fields ?? [];
      const items = s.initStructList(7, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        NotificationFieldCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.groupKey !== undefined) {
      s.setText(8, v.groupKey ?? "");
    }
    s.setUint16(1, ord(A.NOTIFICATION_ALERT_ACTIONS, v.alertAction ?? A.NOTIFICATION_ALERT_ACTIONS[0]!, "NotificationAlertAction"));
    if (v.alertKey !== undefined) {
      s.setText(9, v.alertKey ?? "");
    }
    s.setBool(32, v.sensitive ?? false);
    if (v.libraryOrigin !== undefined) {
      s.setText(10, v.libraryOrigin ?? "");
    }
    if (v.unsubscribeUrl !== undefined) {
      s.setText(11, v.unsubscribeUrl ?? "");
    }
  },
  read(s, caps) {
    const out: T.NotificationMessage = {
      notificationId: s.getText(0),
      notificationType: s.getText(1),
      severity: fromOrd(A.NOTIFICATION_SEVERITYS, s.getUint16(0), "NotificationSeverity"),
      title: s.getText(2),
      text: s.getText(3),
      fields: s.getStructList(7, 0, 2).map((item) => NotificationFieldCodec.read(item, caps)),
      alertAction: fromOrd(A.NOTIFICATION_ALERT_ACTIONS, s.getUint16(1), "NotificationAlertAction"),
      sensitive: s.getBool(32),
    };
    const markdownValue = s.getText(4);
    if (!(markdownValue === "")) {
      out.markdown = markdownValue;
    }
    const htmlValue = s.getText(5);
    if (!(htmlValue === "")) {
      out.html = htmlValue;
    }
    const linkValue = s.getText(6);
    if (!(linkValue === "")) {
      out.link = linkValue;
    }
    const groupKeyValue = s.getText(8);
    if (!(groupKeyValue === "")) {
      out.groupKey = groupKeyValue;
    }
    const alertKeyValue = s.getText(9);
    if (!(alertKeyValue === "")) {
      out.alertKey = alertKeyValue;
    }
    const libraryOriginValue = s.getText(10);
    if (!(libraryOriginValue === "")) {
      out.libraryOrigin = libraryOriginValue;
    }
    const unsubscribeUrlValue = s.getText(11);
    if (!(unsubscribeUrlValue === "")) {
      out.unsubscribeUrl = unsubscribeUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifyDestination` (1 data words, 2 pointers).
 *
 * @internal
 */
export const NotifyDestinationCodec: StructCodec<T.NotifyDestination> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.NOTIFY_DESTINATION_KINDS, v.kind ?? A.NOTIFY_DESTINATION_KINDS[0]!, "NotifyDestinationKind"));
    s.setText(0, v.destinationId ?? "");
    s.setText(1, v.addressJson ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(A.NOTIFY_DESTINATION_KINDS, s.getUint16(0), "NotifyDestinationKind"),
      destinationId: s.getText(0),
      addressJson: s.getText(1),
    };
  },
};

/**
 * Wire codec for `MessageThemeLogo` (1 data words, 2 pointers).
 *
 * @internal
 */
export const MessageThemeLogoCodec: StructCodec<T.MessageThemeLogo> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.png ?? EMPTY_BYTES);
    s.setUint16(0, v.width ?? 0);
    s.setUint16(1, v.height ?? 0);
    s.setText(1, v.alt ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      png: s.getData(0),
      width: s.getUint16(0),
      height: s.getUint16(1),
      alt: s.getText(1),
    };
  },
};

/**
 * Wire codec for `MessageTheme` (1 data words, 14 pointers).
 *
 * @internal
 */
export const MessageThemeCodec: StructCodec<T.MessageTheme> = {
  dataWords: 1,
  pointerCount: 14,
  write(s, v, caps) {
    s.setText(0, v.revision ?? "");
    s.setText(1, v.name ?? "");
    s.setText(2, v.page ?? "");
    s.setText(3, v.card ?? "");
    s.setText(4, v.panel ?? "");
    s.setText(5, v.text ?? "");
    s.setText(6, v.mutedText ?? "");
    s.setText(7, v.accent ?? "");
    s.setText(8, v.line ?? "");
    s.setText(9, v.buttonBackground ?? "");
    s.setText(10, v.buttonText ?? "");
    s.setText(11, v.headingFont ?? "");
    s.setText(12, v.bodyFont ?? "");
    s.setUint16(0, v.cornerRadiusPx ?? 0);
    if (v.logo != null) {
      MessageThemeLogoCodec.write(s.initStruct(13, 1, 2), v.logo, caps);
    }
  },
  read(s, caps) {
    return {
      revision: s.getText(0),
      name: s.getText(1),
      page: s.getText(2),
      card: s.getText(3),
      panel: s.getText(4),
      text: s.getText(5),
      mutedText: s.getText(6),
      accent: s.getText(7),
      line: s.getText(8),
      buttonBackground: s.getText(9),
      buttonText: s.getText(10),
      headingFont: s.getText(11),
      bodyFont: s.getText(12),
      cornerRadiusPx: s.getUint16(0),
      logo: MessageThemeLogoCodec.read(s.getStruct(13, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for `NotifySendParams` (0 data words, 4 pointers).
 *
 * @internal
 */
export const NotifySendParamsCodec: StructCodec<T.NotifySendParams> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    if (v.message != null) {
      NotificationMessageCodec.write(s.initStruct(0, 1, 12), v.message, caps);
    }
    if (v.destination != null) {
      NotifyDestinationCodec.write(s.initStruct(1, 1, 2), v.destination, caps);
    }
    s.setTextList(2, v.recipients ?? []);
    if (v.theme != null) {
      MessageThemeCodec.write(s.initStruct(3, 1, 14), v.theme, caps);
    }
  },
  read(s, caps) {
    return {
      message: NotificationMessageCodec.read(s.getStruct(0, 1, 12), caps),
      destination: NotifyDestinationCodec.read(s.getStruct(1, 1, 2), caps),
      recipients: s.getTextList(2),
      theme: MessageThemeCodec.read(s.getStruct(3, 1, 14), caps),
    };
  },
};

/**
 * Wire codec for `NotifyRecipientResult` (1 data words, 3 pointers).
 *
 * @internal
 */
export const NotifyRecipientResultCodec: StructCodec<T.NotifyRecipientResult> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.recipient ?? "");
    s.setText(1, v.label ?? "");
    s.setUint16(0, ord(A.NOTIFY_SEND_STATES, v.state ?? A.NOTIFY_SEND_STATES[0]!, "NotifySendState"));
    if (v.code !== undefined) {
      s.setText(2, v.code ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.NotifyRecipientResult = {
      recipient: s.getText(0),
      label: s.getText(1),
      state: fromOrd(A.NOTIFY_SEND_STATES, s.getUint16(0), "NotifySendState"),
    };
    const codeValue = s.getText(2);
    if (!(codeValue === "")) {
      out.code = codeValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifySent` (1 data words, 4 pointers).
 *
 * @internal
 */
export const NotifySentCodec: StructCodec<T.NotifySent> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    if (v.providerId !== undefined) {
      s.setText(0, v.providerId ?? "");
    }
    if (v.place !== undefined) {
      s.setText(1, v.place ?? "");
    }
    s.setUint16(0, ord(A.NOTIFY_SEND_STATES, v.state ?? A.NOTIFY_SEND_STATES[0]!, "NotifySendState"));
    if (v.messageId !== undefined) {
      s.setText(2, v.messageId ?? "");
    }
    {
      const list = v.recipients ?? [];
      const items = s.initStructList(3, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        NotifyRecipientResultCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.NotifySent = {
      state: fromOrd(A.NOTIFY_SEND_STATES, s.getUint16(0), "NotifySendState"),
      recipients: s.getStructList(3, 1, 3).map((item) => NotifyRecipientResultCodec.read(item, caps)),
    };
    const providerIdValue = s.getText(0);
    if (!(providerIdValue === "")) {
      out.providerId = providerIdValue;
    }
    const placeValue = s.getText(1);
    if (!(placeValue === "")) {
      out.place = placeValue;
    }
    const messageIdValue = s.getText(2);
    if (!(messageIdValue === "")) {
      out.messageId = messageIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifyDeliveryReport` (2 data words, 4 pointers).
 *
 * @internal
 */
export const NotifyDeliveryReportCodec: StructCodec<T.NotifyDeliveryReport> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.eventId ?? "");
    s.setUint16(0, ord(A.NOTIFY_REPORT_KINDS, v.kind ?? A.NOTIFY_REPORT_KINDS[0]!, "NotifyReportKind"));
    s.setText(1, v.message ?? "");
    if (v.recipient !== undefined) {
      s.setText(2, v.recipient ?? "");
    }
    if (v.code !== undefined) {
      s.setText(3, v.code ?? "");
    }
    s.setUint64(1, BigInt(v.occurredAtMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.NotifyDeliveryReport = {
      eventId: s.getText(0),
      kind: fromOrd(A.NOTIFY_REPORT_KINDS, s.getUint16(0), "NotifyReportKind"),
      message: s.getText(1),
      occurredAtMs: Number(s.getUint64(1)),
    };
    const recipientValue = s.getText(2);
    if (!(recipientValue === "")) {
      out.recipient = recipientValue;
    }
    const codeValue = s.getText(3);
    if (!(codeValue === "")) {
      out.code = codeValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifyReportParams` (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyReportParamsCodec: StructCodec<T.NotifyReportParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.reports ?? [];
      const items = s.initStructList(0, list.length, 2, 4);
      for (let i = 0; i < items.length; i++) {
        NotifyDeliveryReportCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      reports: s.getStructList(0, 2, 4).map((item) => NotifyDeliveryReportCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `NotifyReported` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyReportedCodec: StructCodec<T.NotifyReported> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.recorded ?? 0);
    s.setUint32(1, v.ignored ?? 0);
    s.setTextList(0, v.unmatched ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      recorded: s.getUint32(0),
      ignored: s.getUint32(1),
      unmatched: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for `NotifyReportReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyReportReplyCodec: StructCodec<T.NotifyReportReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifyReportedCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifyReportReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifyReportedCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifyReportReply", disc);
    }
  },
};

/**
 * Wire codec for `NotifySendReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NotifySendReplyCodec: StructCodec<T.NotifySendReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifySentCodec.write(s.initStruct(0, 1, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifySendReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifySentCodec.read(s.getStruct(0, 1, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifySendReply", disc);
    }
  },
};

/**
 * Wire codec for `NotifyValidateParams` (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyValidateParamsCodec: StructCodec<T.NotifyValidateParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.addressJson ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      addressJson: s.getText(0),
    };
  },
};

/**
 * Wire codec for `NotifyValidated` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NotifyValidatedCodec: StructCodec<T.NotifyValidated> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.addressJson ?? "");
    if (v.label !== undefined) {
      s.setText(1, v.label ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.NotifyValidated = {
      addressJson: s.getText(0),
    };
    const labelValue = s.getText(1);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifyValidateReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyValidateReplyCodec: StructCodec<T.NotifyValidateReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifyValidatedCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifyValidateReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifyValidatedCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifyValidateReply", disc);
    }
  },
};

/**
 * Wire codec for `NotifyDeliverabilityParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NotifyDeliverabilityParamsCodec: StructCodec<T.NotifyDeliverabilityParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.message != null) {
      NotificationMessageCodec.write(s.initStruct(0, 1, 12), v.message, caps);
    }
    if (v.theme != null) {
      MessageThemeCodec.write(s.initStruct(1, 1, 14), v.theme, caps);
    }
  },
  read(s, caps) {
    return {
      message: NotificationMessageCodec.read(s.getStruct(0, 1, 12), caps),
      theme: MessageThemeCodec.read(s.getStruct(1, 1, 14), caps),
    };
  },
};

/**
 * Wire codec for `NotifyDeliverabilityCheck` (1 data words, 3 pointers).
 *
 * @internal
 */
export const NotifyDeliverabilityCheckCodec: StructCodec<T.NotifyDeliverabilityCheck> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.service ?? "");
    s.setUint16(0, ord(A.NOTIFY_CHECK_OUTCOMES, v.outcome ?? A.NOTIFY_CHECK_OUTCOMES[0]!, "NotifyCheckOutcome"));
    s.setText(1, v.summary ?? "");
    if (v.reportUrl !== undefined) {
      s.setText(2, v.reportUrl ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.NotifyDeliverabilityCheck = {
      service: s.getText(0),
      outcome: fromOrd(A.NOTIFY_CHECK_OUTCOMES, s.getUint16(0), "NotifyCheckOutcome"),
      summary: s.getText(1),
    };
    const reportUrlValue = s.getText(2);
    if (!(reportUrlValue === "")) {
      out.reportUrl = reportUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifyDeliverabilityAdvice` (1 data words, 3 pointers).
 *
 * @internal
 */
export const NotifyDeliverabilityAdviceCodec: StructCodec<T.NotifyDeliverabilityAdvice> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.NOTIFY_CHECK_OUTCOMES, v.outcome ?? A.NOTIFY_CHECK_OUTCOMES[0]!, "NotifyCheckOutcome"));
    s.setText(0, v.title ?? "");
    s.setText(1, v.detail ?? "");
    s.setTextList(2, v.sources ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      outcome: fromOrd(A.NOTIFY_CHECK_OUTCOMES, s.getUint16(0), "NotifyCheckOutcome"),
      title: s.getText(0),
      detail: s.getText(1),
      sources: s.getTextList(2),
    };
  },
};

/**
 * Wire codec for `NotifyDeliverabilityReport` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NotifyDeliverabilityReportCodec: StructCodec<T.NotifyDeliverabilityReport> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.checks ?? [];
      const items = s.initStructList(0, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        NotifyDeliverabilityCheckCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.advice ?? [];
      const items = s.initStructList(1, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        NotifyDeliverabilityAdviceCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      checks: s.getStructList(0, 1, 3).map((item) => NotifyDeliverabilityCheckCodec.read(item, caps)),
      advice: s.getStructList(1, 1, 3).map((item) => NotifyDeliverabilityAdviceCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `NotifyDeliverabilityReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyDeliverabilityReplyCodec: StructCodec<T.NotifyDeliverabilityReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifyDeliverabilityReportCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifyDeliverabilityReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifyDeliverabilityReportCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifyDeliverabilityReply", disc);
    }
  },
};

/**
 * Wire codec for `NotifyRaiseParams` (1 data words, 6 pointers).
 *
 * @internal
 */
export const NotifyRaiseParamsCodec: StructCodec<T.NotifyRaiseParams> = {
  dataWords: 1,
  pointerCount: 6,
  write(s, v, caps) {
    s.setText(0, v.notificationType ?? "");
    {
      const list = v.fields ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        NotificationFieldCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.patronId !== undefined) {
      s.setText(2, v.patronId ?? "");
    }
    if (v.linkPath !== undefined) {
      s.setText(3, v.linkPath ?? "");
    }
    if (v.groupKey !== undefined) {
      s.setText(4, v.groupKey ?? "");
    }
    s.setUint16(0, ord(A.NOTIFICATION_ALERT_ACTIONS, v.alertAction ?? A.NOTIFICATION_ALERT_ACTIONS[0]!, "NotificationAlertAction"));
    if (v.alertKey !== undefined) {
      s.setText(5, v.alertKey ?? "");
    }
  },
  read(s, caps) {
    const out: T.NotifyRaiseParams = {
      notificationType: s.getText(0),
      fields: s.getStructList(1, 0, 2).map((item) => NotificationFieldCodec.read(item, caps)),
      alertAction: fromOrd(A.NOTIFICATION_ALERT_ACTIONS, s.getUint16(0), "NotificationAlertAction"),
    };
    const patronIdValue = s.getText(2);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const linkPathValue = s.getText(3);
    if (!(linkPathValue === "")) {
      out.linkPath = linkPathValue;
    }
    const groupKeyValue = s.getText(4);
    if (!(groupKeyValue === "")) {
      out.groupKey = groupKeyValue;
    }
    const alertKeyValue = s.getText(5);
    if (!(alertKeyValue === "")) {
      out.alertKey = alertKeyValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NotifyRaised` (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyRaisedCodec: StructCodec<T.NotifyRaised> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.notificationId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      notificationId: s.getText(0),
    };
  },
};

/**
 * Wire codec for `NotifyRaiseReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NotifyRaiseReplyCodec: StructCodec<T.NotifyRaiseReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NotifyRaisedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NotifyRaiseReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NotifyRaisedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NotifyRaiseReply", disc);
    }
  },
};

/**
 * Wire codec for `DataPoint` (0 data words, 3 pointers).
 *
 * @internal
 */
export const DataPointCodec: StructCodec<T.DataPoint> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.blobs ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        DataPointValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setFloat64List(1, v.doubles ?? []);
    {
      const list = v.indexes ?? [];
      const items = s.initStructList(2, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        DataPointValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      blobs: s.getStructList(0, 1, 1).map((item) => DataPointValueCodec.read(item, caps)),
      doubles: s.getFloat64List(1),
      indexes: s.getStructList(2, 1, 1).map((item) => DataPointValueCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `DataPointValue` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DataPointValueCodec: StructCodec<T.DataPointValue> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "null":
        s.setUint16(0, 0);
        break;
      case "text":
        s.setUint16(0, 1);
        s.setText(0, v.value ?? "");
        break;
      case "bytes":
        s.setUint16(0, 2);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      default:
        throw unknownUnion("DataPointValue", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "null" };
      case 1:
        return { kind: "text", value: s.getText(0) };
      case 2:
        return { kind: "bytes", value: s.getData(0) };
      default:
        throw unknownUnion("DataPointValue", disc);
    }
  },
};

/**
 * Wire codec for `DataPointsWritten` (1 data words, 0 pointers).
 *
 * @internal
 */
export const DataPointsWrittenCodec: StructCodec<T.DataPointsWritten> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.accepted ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      accepted: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `WriteDataPointsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WriteDataPointsReplyCodec: StructCodec<T.WriteDataPointsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DataPointsWrittenCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WriteDataPointsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DataPointsWrittenCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WriteDataPointsReply", disc);
    }
  },
};

/**
 * Wire codec for `AiModel` (2 data words, 3 pointers).
 *
 * @internal
 */
export const AiModelCodec: StructCodec<T.AiModel> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.modelId ?? "");
    s.setUint16(0, ord(A.AI_TASKS, v.task ?? A.AI_TASKS[0]!, "AiTask"));
    s.setText(1, v.revision ?? "");
    if (v.dimensions !== undefined) {
      s.setUint32(1, v.dimensions ?? 0);
    }
    if (v.maxTokens !== undefined) {
      s.setUint32(2, v.maxTokens ?? 0);
    }
    s.setTextList(2, v.languages ?? []);
    if (v.maxAudioMs !== undefined) {
      s.setUint32(3, v.maxAudioMs ?? 0);
    }
    s.setBool(16, v.wordTimes ?? false);
  },
  read(s, caps) {
    void caps;
    const out: T.AiModel = {
      modelId: s.getText(0),
      task: fromOrd(A.AI_TASKS, s.getUint16(0), "AiTask"),
      revision: s.getText(1),
      languages: s.getTextList(2),
      wordTimes: s.getBool(16),
    };
    const dimensionsValue = s.getUint32(1);
    if (!(dimensionsValue === 0)) {
      out.dimensions = dimensionsValue;
    }
    const maxTokensValue = s.getUint32(2);
    if (!(maxTokensValue === 0)) {
      out.maxTokens = maxTokensValue;
    }
    const maxAudioMsValue = s.getUint32(3);
    if (!(maxAudioMsValue === 0)) {
      out.maxAudioMs = maxAudioMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `AiModelList` (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiModelListCodec: StructCodec<T.AiModelList> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.models ?? [];
      const items = s.initStructList(0, list.length, 2, 3);
      for (let i = 0; i < items.length; i++) {
        AiModelCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      models: s.getStructList(0, 2, 3).map((item) => AiModelCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `AiModelsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const AiModelsReplyCodec: StructCodec<T.AiModelsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          AiModelListCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("AiModelsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: AiModelListCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("AiModelsReply", disc);
    }
  },
};

/**
 * Wire codec for `AiEmbedText` (1 data words, 1 pointers).
 *
 * @internal
 */
export const AiEmbedTextCodec: StructCodec<T.AiEmbedText> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.text ?? "");
    s.setUint16(0, ord(A.AI_TEXT_ROLES, v.role ?? A.AI_TEXT_ROLES[0]!, "AiTextRole"));
  },
  read(s, caps) {
    void caps;
    return {
      text: s.getText(0),
      role: fromOrd(A.AI_TEXT_ROLES, s.getUint16(0), "AiTextRole"),
    };
  },
};

/**
 * Wire codec for `AiTextEmbeddingsInput` (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiTextEmbeddingsInputCodec: StructCodec<T.AiTextEmbeddingsInput> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.texts ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        AiEmbedTextCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      texts: s.getStructList(0, 1, 1).map((item) => AiEmbedTextCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `AiTextEmbeddingsOutput` (1 data words, 3 pointers).
 *
 * @internal
 */
export const AiTextEmbeddingsOutputCodec: StructCodec<T.AiTextEmbeddingsOutput> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.dimensions ?? 0);
    s.setData(0, v.vectors ?? EMPTY_BYTES);
    s.setText(1, v.revision ?? "");
    s.setUint32List(2, v.fallbacks ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      dimensions: s.getUint32(0),
      vectors: s.getData(0),
      revision: s.getText(1),
      fallbacks: s.getUint32List(2),
    };
  },
};

/**
 * Wire codec for `AiSpeechToTextInput` (0 data words, 3 pointers).
 *
 * @internal
 */
export const AiSpeechToTextInputCodec: StructCodec<T.AiSpeechToTextInput> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.audio ?? EMPTY_BYTES);
    if (v.language !== undefined) {
      s.setText(1, v.language ?? "");
    }
    s.setTextList(2, v.hints ?? []);
  },
  read(s, caps) {
    void caps;
    const out: T.AiSpeechToTextInput = {
      audio: s.getData(0),
      hints: s.getTextList(2),
    };
    const languageValue = s.getText(1);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    return out;
  },
};

/**
 * Wire codec for `AiSpeechWord` (1 data words, 1 pointers).
 *
 * @internal
 */
export const AiSpeechWordCodec: StructCodec<T.AiSpeechWord> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.text ?? "");
    s.setUint32(0, v.startMs ?? 0);
    s.setUint32(1, v.endMs ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      text: s.getText(0),
      startMs: s.getUint32(0),
      endMs: s.getUint32(1),
    };
  },
};

/**
 * Wire codec for `AiSpeechToTextOutput` (1 data words, 4 pointers).
 *
 * @internal
 */
export const AiSpeechToTextOutputCodec: StructCodec<T.AiSpeechToTextOutput> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.text ?? "");
    {
      const list = v.words ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        AiSpeechWordCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.language !== undefined) {
      s.setText(2, v.language ?? "");
    }
    s.setText(3, v.revision ?? "");
    if (v.confidence !== undefined) {
      s.setUint32(0, v.confidence ?? 0);
    }
  },
  read(s, caps) {
    const out: T.AiSpeechToTextOutput = {
      text: s.getText(0),
      words: s.getStructList(1, 1, 1).map((item) => AiSpeechWordCodec.read(item, caps)),
      revision: s.getText(3),
    };
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const confidenceValue = s.getUint32(0);
    if (!(confidenceValue === 0)) {
      out.confidence = confidenceValue;
    }
    return out;
  },
};

/**
 * Wire codec for `AiInput` (0 data words, 2 pointers).
 *
 * @internal
 */
export const AiInputCodec: StructCodec<T.AiInput> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.textEmbeddings != null) {
      AiTextEmbeddingsInputCodec.write(s.initStruct(0, 0, 1), v.textEmbeddings, caps);
    }
    if (v.speechToText != null) {
      AiSpeechToTextInputCodec.write(s.initStruct(1, 0, 3), v.speechToText, caps);
    }
  },
  read(s, caps) {
    return {
      textEmbeddings: AiTextEmbeddingsInputCodec.read(s.getStruct(0, 0, 1), caps),
      speechToText: AiSpeechToTextInputCodec.read(s.getStruct(1, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for `AiOutput` (0 data words, 2 pointers).
 *
 * @internal
 */
export const AiOutputCodec: StructCodec<T.AiOutput> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.textEmbeddings != null) {
      AiTextEmbeddingsOutputCodec.write(s.initStruct(0, 1, 3), v.textEmbeddings, caps);
    }
    if (v.speechToText != null) {
      AiSpeechToTextOutputCodec.write(s.initStruct(1, 1, 4), v.speechToText, caps);
    }
  },
  read(s, caps) {
    return {
      textEmbeddings: AiTextEmbeddingsOutputCodec.read(s.getStruct(0, 1, 3), caps),
      speechToText: AiSpeechToTextOutputCodec.read(s.getStruct(1, 1, 4), caps),
    };
  },
};

/**
 * Wire codec for `AiRunParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const AiRunParamsCodec: StructCodec<T.AiRunParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.model ?? "");
    if (v.input != null) {
      AiInputCodec.write(s.initStruct(1, 0, 2), v.input, caps);
    }
  },
  read(s, caps) {
    return {
      model: s.getText(0),
      input: AiInputCodec.read(s.getStruct(1, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for `AiRunOk` (0 data words, 2 pointers).
 *
 * @internal
 */
export const AiRunOkCodec: StructCodec<T.AiRunOk> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.output != null) {
      AiOutputCodec.write(s.initStruct(0, 0, 2), v.output, caps);
    }
    if (v.model !== undefined) {
      s.setText(1, v.model ?? "");
    }
  },
  read(s, caps) {
    const out: T.AiRunOk = {
      output: AiOutputCodec.read(s.getStruct(0, 0, 2), caps),
    };
    const modelValue = s.getText(1);
    if (!(modelValue === "")) {
      out.model = modelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `AiRunReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const AiRunReplyCodec: StructCodec<T.AiRunReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          AiRunOkCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("AiRunReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: AiRunOkCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("AiRunReply", disc);
    }
  },
};

/**
 * Wire codec for `BookRef` (0 data words, 6 pointers).
 *
 * @internal
 */
export const BookRefCodec: StructCodec<T.BookRef> = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    if (v.editionId !== undefined) {
      s.setText(1, v.editionId ?? "");
    }
    if (v.productId !== undefined) {
      s.setText(2, v.productId ?? "");
    }
    if (v.pluginKey !== undefined) {
      s.setText(3, v.pluginKey ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(4, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(5, v.isbn ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.BookRef = {
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const editionIdValue = s.getText(1);
    if (!(editionIdValue === "")) {
      out.editionId = editionIdValue;
    }
    const productIdValue = s.getText(2);
    if (!(productIdValue === "")) {
      out.productId = productIdValue;
    }
    const pluginKeyValue = s.getText(3);
    if (!(pluginKeyValue === "")) {
      out.pluginKey = pluginKeyValue;
    }
    const asinValue = s.getText(4);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(5);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WishAdd` (0 data words, 3 pointers).
 *
 * @internal
 */
export const WishAddCodec: StructCodec<T.WishAdd> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    if (v.title !== undefined) {
      s.setText(1, v.title ?? "");
    }
    if (v.authors !== undefined) {
      s.setText(2, v.authors ?? "");
    }
  },
  read(s, caps) {
    const out: T.WishAdd = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
    };
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const authorsValue = s.getText(2);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ActivityFollowRef` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityFollowRefCodec: StructCodec<T.ActivityFollowRef> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.ACTIVITY_FOLLOW_KINDS, v.kind ?? A.ACTIVITY_FOLLOW_KINDS[0]!, "ActivityFollowKind"));
    s.setText(0, v.id ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(A.ACTIVITY_FOLLOW_KINDS, s.getUint16(0), "ActivityFollowKind"),
      id: s.getText(0),
    };
  },
};

/**
 * Wire codec for `PositionSet` (2 data words, 1 pointers).
 *
 * @internal
 */
export const PositionSetCodec: StructCodec<T.PositionSet> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    s.setUint64(0, BigInt(v.positionMs ?? 0));
    if (v.changedAtUnixMs !== undefined) {
      s.setUint64(1, BigInt(v.changedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.PositionSet = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
      positionMs: Number(s.getUint64(0)),
    };
    const changedAtUnixMsValue = Number(s.getUint64(1));
    if (!(changedAtUnixMsValue === 0)) {
      out.changedAtUnixMs = changedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FinishedSet` (2 data words, 1 pointers).
 *
 * @internal
 */
export const FinishedSetCodec: StructCodec<T.FinishedSet> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    s.setBool(0, v.finished ?? false);
    if (v.changedAtUnixMs !== undefined) {
      s.setUint64(1, BigInt(v.changedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.FinishedSet = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
      finished: s.getBool(0),
    };
    const changedAtUnixMsValue = Number(s.getUint64(1));
    if (!(changedAtUnixMsValue === 0)) {
      out.changedAtUnixMs = changedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ReadingStatusSet` (2 data words, 3 pointers).
 *
 * @internal
 */
export const ReadingStatusSetCodec: StructCodec<T.ReadingStatusSet> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    s.setUint16(0, ord(A.READING_STATUSS, v.status ?? A.READING_STATUSS[0]!, "ReadingStatus"));
    if (v.startedOn !== undefined) {
      s.setText(1, v.startedOn ?? "");
    }
    if (v.finishedOn !== undefined) {
      s.setText(2, v.finishedOn ?? "");
    }
    if (v.changedAtUnixMs !== undefined) {
      s.setUint64(1, BigInt(v.changedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.ReadingStatusSet = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
      status: fromOrd(A.READING_STATUSS, s.getUint16(0), "ReadingStatus"),
    };
    const startedOnValue = s.getText(1);
    if (!(startedOnValue === "")) {
      out.startedOn = startedOnValue;
    }
    const finishedOnValue = s.getText(2);
    if (!(finishedOnValue === "")) {
      out.finishedOn = finishedOnValue;
    }
    const changedAtUnixMsValue = Number(s.getUint64(1));
    if (!(changedAtUnixMsValue === 0)) {
      out.changedAtUnixMs = changedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `RatingSet` (4 data words, 1 pointers).
 *
 * @internal
 */
export const RatingSetCodec: StructCodec<T.RatingSet> = {
  dataWords: 4,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    if (v.overall !== undefined) {
      s.setFloat64(0, v.overall ?? 0);
    }
    if (v.performance !== undefined) {
      s.setFloat64(1, v.performance ?? 0);
    }
    if (v.story !== undefined) {
      s.setFloat64(2, v.story ?? 0);
    }
    if (v.changedAtUnixMs !== undefined) {
      s.setUint64(3, BigInt(v.changedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.RatingSet = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
    };
    const overallValue = s.getFloat64(0);
    if (!(overallValue === 0)) {
      out.overall = overallValue;
    }
    const performanceValue = s.getFloat64(1);
    if (!(performanceValue === 0)) {
      out.performance = performanceValue;
    }
    const storyValue = s.getFloat64(2);
    if (!(storyValue === 0)) {
      out.story = storyValue;
    }
    const changedAtUnixMsValue = Number(s.getUint64(3));
    if (!(changedAtUnixMsValue === 0)) {
      out.changedAtUnixMs = changedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ReviewSet` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ReviewSetCodec: StructCodec<T.ReviewSet> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    if (v.title !== undefined) {
      s.setText(1, v.title ?? "");
    }
    s.setText(2, v.text ?? "");
    if (v.changedAtUnixMs !== undefined) {
      s.setUint64(0, BigInt(v.changedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.ReviewSet = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
      text: s.getText(2),
    };
    const titleValue = s.getText(1);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const changedAtUnixMsValue = Number(s.getUint64(0));
    if (!(changedAtUnixMsValue === 0)) {
      out.changedAtUnixMs = changedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ActivityRemove` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityRemoveCodec: StructCodec<T.ActivityRemove> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    if (v.changedAtUnixMs !== undefined) {
      s.setUint64(0, BigInt(v.changedAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.ActivityRemove = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
    };
    const changedAtUnixMsValue = Number(s.getUint64(0));
    if (!(changedAtUnixMsValue === 0)) {
      out.changedAtUnixMs = changedAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ActivityChange` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityChangeCodec: StructCodec<T.ActivityChange> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "addWish":
        s.setUint16(0, 0);
        if (v.value != null) {
          WishAddCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "removeWish":
        s.setUint16(0, 1);
        if (v.value != null) {
          BookRefCodec.write(s.initStruct(0, 0, 6), v.value, caps);
        }
        break;
      case "addFollow":
        s.setUint16(0, 2);
        if (v.value != null) {
          ActivityFollowRefCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "removeFollow":
        s.setUint16(0, 3);
        if (v.value != null) {
          ActivityFollowRefCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "setPosition":
        s.setUint16(0, 4);
        if (v.value != null) {
          PositionSetCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      case "setFinished":
        s.setUint16(0, 5);
        if (v.value != null) {
          FinishedSetCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      case "setReadingStatus":
        s.setUint16(0, 6);
        if (v.value != null) {
          ReadingStatusSetCodec.write(s.initStruct(0, 2, 3), v.value, caps);
        }
        break;
      case "setRating":
        s.setUint16(0, 7);
        if (v.value != null) {
          RatingSetCodec.write(s.initStruct(0, 4, 1), v.value, caps);
        }
        break;
      case "removeRating":
        s.setUint16(0, 8);
        if (v.value != null) {
          ActivityRemoveCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "setReview":
        s.setUint16(0, 9);
        if (v.value != null) {
          ReviewSetCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "removeReview":
        s.setUint16(0, 10);
        if (v.value != null) {
          ActivityRemoveCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ActivityChange", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "addWish", value: WishAddCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "removeWish", value: BookRefCodec.read(s.getStruct(0, 0, 6), caps) };
      case 2:
        return { kind: "addFollow", value: ActivityFollowRefCodec.read(s.getStruct(0, 1, 1), caps) };
      case 3:
        return { kind: "removeFollow", value: ActivityFollowRefCodec.read(s.getStruct(0, 1, 1), caps) };
      case 4:
        return { kind: "setPosition", value: PositionSetCodec.read(s.getStruct(0, 2, 1), caps) };
      case 5:
        return { kind: "setFinished", value: FinishedSetCodec.read(s.getStruct(0, 2, 1), caps) };
      case 6:
        return { kind: "setReadingStatus", value: ReadingStatusSetCodec.read(s.getStruct(0, 2, 3), caps) };
      case 7:
        return { kind: "setRating", value: RatingSetCodec.read(s.getStruct(0, 4, 1), caps) };
      case 8:
        return { kind: "removeRating", value: ActivityRemoveCodec.read(s.getStruct(0, 1, 1), caps) };
      case 9:
        return { kind: "setReview", value: ReviewSetCodec.read(s.getStruct(0, 1, 3), caps) };
      case 10:
        return { kind: "removeReview", value: ActivityRemoveCodec.read(s.getStruct(0, 1, 1), caps) };
      default:
        throw unknownUnion("ActivityChange", disc);
    }
  },
};

/**
 * Wire codec for `ActivityEdit` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ActivityEditCodec: StructCodec<T.ActivityEdit> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.patronId ?? "");
    if (v.change != null) {
      ActivityChangeCodec.write(s.initStruct(1, 1, 1), v.change, caps);
    }
  },
  read(s, caps) {
    return {
      patronId: s.getText(0),
      change: ActivityChangeCodec.read(s.getStruct(1, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for `ActivityChanged` (1 data words, 0 pointers).
 *
 * @internal
 */
export const ActivityChangedCodec: StructCodec<T.ActivityChanged> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.ACTIVITY_OUTCOMES, v.outcome ?? A.ACTIVITY_OUTCOMES[0]!, "ActivityOutcome"));
  },
  read(s, caps) {
    void caps;
    return {
      outcome: fromOrd(A.ACTIVITY_OUTCOMES, s.getUint16(0), "ActivityOutcome"),
    };
  },
};

/**
 * Wire codec for `ActivityChangeReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityChangeReplyCodec: StructCodec<T.ActivityChangeReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ActivityChangedCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ActivityChangeReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ActivityChangedCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ActivityChangeReply", disc);
    }
  },
};

/**
 * Wire codec for `ActivityQuery` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ActivityQueryCodec: StructCodec<T.ActivityQuery> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.ACTIVITY_KINDS, v.kind ?? A.ACTIVITY_KINDS[0]!, "ActivityKind"));
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    if (v.workId !== undefined) {
      s.setText(1, v.workId ?? "");
    }
    if (v.cursor !== undefined) {
      s.setText(2, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(1, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ActivityQuery = {
      kind: fromOrd(A.ACTIVITY_KINDS, s.getUint16(0), "ActivityKind"),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const workIdValue = s.getText(1);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const cursorValue = s.getText(2);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(1);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WishEntry` (1 data words, 7 pointers).
 *
 * @internal
 */
export const WishEntryCodec: StructCodec<T.WishEntry> = {
  dataWords: 1,
  pointerCount: 7,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    s.setText(1, v.workId ?? "");
    if (v.editionId !== undefined) {
      s.setText(2, v.editionId ?? "");
    }
    s.setText(3, v.title ?? "");
    if (v.authors !== undefined) {
      s.setText(4, v.authors ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(5, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(6, v.isbn ?? "");
    }
    s.setUint64(0, BigInt(v.createdAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.WishEntry = {
      workId: s.getText(1),
      title: s.getText(3),
      createdAtUnixMs: Number(s.getUint64(0)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const editionIdValue = s.getText(2);
    if (!(editionIdValue === "")) {
      out.editionId = editionIdValue;
    }
    const authorsValue = s.getText(4);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const asinValue = s.getText(5);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(6);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FollowEntry` (1 data words, 3 pointers).
 *
 * @internal
 */
export const FollowEntryCodec: StructCodec<T.FollowEntry> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    if (v.follow != null) {
      ActivityFollowRefCodec.write(s.initStruct(1, 1, 1), v.follow, caps);
    }
    s.setText(2, v.name ?? "");
    s.setUint64(0, BigInt(v.createdAtUnixMs ?? 0));
  },
  read(s, caps) {
    const out: T.FollowEntry = {
      follow: ActivityFollowRefCodec.read(s.getStruct(1, 1, 1), caps),
      name: s.getText(2),
      createdAtUnixMs: Number(s.getUint64(0)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ProgressEntry` (4 data words, 3 pointers).
 *
 * @internal
 */
export const ProgressEntryCodec: StructCodec<T.ProgressEntry> = {
  dataWords: 4,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    if (v.workId !== undefined) {
      s.setText(1, v.workId ?? "");
    }
    s.setText(2, v.editionId ?? "");
    s.setUint64(0, BigInt(v.positionMs ?? 0));
    if (v.durationMs !== undefined) {
      s.setUint64(1, BigInt(v.durationMs ?? 0));
    }
    s.setBool(128, v.finished ?? false);
    s.setUint64(3, BigInt(v.changedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.ProgressEntry = {
      editionId: s.getText(2),
      positionMs: Number(s.getUint64(0)),
      finished: s.getBool(128),
      changedAtUnixMs: Number(s.getUint64(3)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const workIdValue = s.getText(1);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const durationMsValue = Number(s.getUint64(1));
    if (!(durationMsValue === 0)) {
      out.durationMs = durationMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ReadingStatusEntry` (2 data words, 4 pointers).
 *
 * @internal
 */
export const ReadingStatusEntryCodec: StructCodec<T.ReadingStatusEntry> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    s.setText(1, v.workId ?? "");
    s.setUint16(0, ord(A.READING_STATUSS, v.status ?? A.READING_STATUSS[0]!, "ReadingStatus"));
    s.setBool(16, v.finished ?? false);
    if (v.startedOn !== undefined) {
      s.setText(2, v.startedOn ?? "");
    }
    if (v.finishedOn !== undefined) {
      s.setText(3, v.finishedOn ?? "");
    }
    s.setUint64(1, BigInt(v.changedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.ReadingStatusEntry = {
      workId: s.getText(1),
      status: fromOrd(A.READING_STATUSS, s.getUint16(0), "ReadingStatus"),
      finished: s.getBool(16),
      changedAtUnixMs: Number(s.getUint64(1)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const startedOnValue = s.getText(2);
    if (!(startedOnValue === "")) {
      out.startedOn = startedOnValue;
    }
    const finishedOnValue = s.getText(3);
    if (!(finishedOnValue === "")) {
      out.finishedOn = finishedOnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `RatingEntry` (4 data words, 2 pointers).
 *
 * @internal
 */
export const RatingEntryCodec: StructCodec<T.RatingEntry> = {
  dataWords: 4,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    s.setText(1, v.workId ?? "");
    if (v.overall !== undefined) {
      s.setFloat64(0, v.overall ?? 0);
    }
    if (v.performance !== undefined) {
      s.setFloat64(1, v.performance ?? 0);
    }
    if (v.story !== undefined) {
      s.setFloat64(2, v.story ?? 0);
    }
    s.setUint64(3, BigInt(v.changedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.RatingEntry = {
      workId: s.getText(1),
      changedAtUnixMs: Number(s.getUint64(3)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const overallValue = s.getFloat64(0);
    if (!(overallValue === 0)) {
      out.overall = overallValue;
    }
    const performanceValue = s.getFloat64(1);
    if (!(performanceValue === 0)) {
      out.performance = performanceValue;
    }
    const storyValue = s.getFloat64(2);
    if (!(storyValue === 0)) {
      out.story = storyValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ReviewEntry` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ReviewEntryCodec: StructCodec<T.ReviewEntry> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    s.setText(1, v.workId ?? "");
    s.setUint64(0, BigInt(v.changedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.ReviewEntry = {
      workId: s.getText(1),
      changedAtUnixMs: Number(s.getUint64(0)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ActivityEntry` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityEntryCodec: StructCodec<T.ActivityEntry> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "wish":
        s.setUint16(0, 0);
        if (v.value != null) {
          WishEntryCodec.write(s.initStruct(0, 1, 7), v.value, caps);
        }
        break;
      case "follow":
        s.setUint16(0, 1);
        if (v.value != null) {
          FollowEntryCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "progress":
        s.setUint16(0, 2);
        if (v.value != null) {
          ProgressEntryCodec.write(s.initStruct(0, 4, 3), v.value, caps);
        }
        break;
      case "readingStatus":
        s.setUint16(0, 3);
        if (v.value != null) {
          ReadingStatusEntryCodec.write(s.initStruct(0, 2, 4), v.value, caps);
        }
        break;
      case "rating":
        s.setUint16(0, 4);
        if (v.value != null) {
          RatingEntryCodec.write(s.initStruct(0, 4, 2), v.value, caps);
        }
        break;
      case "review":
        s.setUint16(0, 5);
        if (v.value != null) {
          ReviewEntryCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ActivityEntry", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "wish", value: WishEntryCodec.read(s.getStruct(0, 1, 7), caps) };
      case 1:
        return { kind: "follow", value: FollowEntryCodec.read(s.getStruct(0, 1, 3), caps) };
      case 2:
        return { kind: "progress", value: ProgressEntryCodec.read(s.getStruct(0, 4, 3), caps) };
      case 3:
        return { kind: "readingStatus", value: ReadingStatusEntryCodec.read(s.getStruct(0, 2, 4), caps) };
      case 4:
        return { kind: "rating", value: RatingEntryCodec.read(s.getStruct(0, 4, 2), caps) };
      case 5:
        return { kind: "review", value: ReviewEntryCodec.read(s.getStruct(0, 1, 2), caps) };
      default:
        throw unknownUnion("ActivityEntry", disc);
    }
  },
};

/**
 * Wire codec for `ActivityPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ActivityPageCodec: StructCodec<T.ActivityPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.entries ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        ActivityEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.ActivityPage = {
      entries: s.getStructList(0, 1, 1).map((item) => ActivityEntryCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ActivityListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityListReplyCodec: StructCodec<T.ActivityListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ActivityPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ActivityListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ActivityPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ActivityListReply", disc);
    }
  },
};

/**
 * Wire codec for `PatronListParams` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PatronListParamsCodec: StructCodec<T.PatronListParams> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.cursor !== undefined) {
      s.setText(0, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PatronListParams = {
    };
    const cursorValue = s.getText(0);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PatronEntry` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PatronEntryCodec: StructCodec<T.PatronEntry> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.patronId ?? "");
    s.setText(1, v.name ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      patronId: s.getText(0),
      name: s.getText(1),
    };
  },
};

/**
 * Wire codec for `PatronPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PatronPageCodec: StructCodec<T.PatronPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.patrons ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PatronEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.PatronPage = {
      patrons: s.getStructList(0, 0, 2).map((item) => PatronEntryCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PatronListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PatronListReplyCodec: StructCodec<T.PatronListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PatronPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PatronListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PatronPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PatronListReply", disc);
    }
  },
};

/**
 * Wire codec for `PatronLinkParams` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PatronLinkParamsCodec: StructCodec<T.PatronLinkParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.externalId ?? "");
    s.setText(1, v.label ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      externalId: s.getText(0),
      label: s.getText(1),
    };
  },
};

/**
 * Wire codec for `PatronLinkUrl` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PatronLinkUrlCodec: StructCodec<T.PatronLinkUrl> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.url ?? "");
    s.setUint64(0, BigInt(v.expiresAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      url: s.getText(0),
      expiresAtUnixMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `PatronLinkUrlReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PatronLinkUrlReplyCodec: StructCodec<T.PatronLinkUrlReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PatronLinkUrlCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PatronLinkUrlReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PatronLinkUrlCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PatronLinkUrlReply", disc);
    }
  },
};

/**
 * Wire codec for `PatronLinked` (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronLinkedCodec: StructCodec<T.PatronLinked> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PatronLinked = {
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PatronLinkedReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PatronLinkedReplyCodec: StructCodec<T.PatronLinkedReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PatronLinkedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PatronLinkedReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PatronLinkedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PatronLinkedReply", disc);
    }
  },
};

/**
 * Wire codec for `LinkCodeMade` (2 data words, 1 pointers).
 *
 * @internal
 */
export const LinkCodeMadeCodec: StructCodec<T.LinkCodeMade> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.LINK_CODE_KINDS, v.kind ?? A.LINK_CODE_KINDS[0]!, "LinkCodeKind"));
    s.setText(0, v.codeHash ?? "");
    s.setUint64(1, BigInt(v.expiresAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(A.LINK_CODE_KINDS, s.getUint16(0), "LinkCodeKind"),
      codeHash: s.getText(0),
      expiresAtUnixMs: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `RedeemCodeParams` (1 data words, 4 pointers).
 *
 * @internal
 */
export const RedeemCodeParamsCodec: StructCodec<T.RedeemCodeParams> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.LINK_CODE_KINDS, v.kind ?? A.LINK_CODE_KINDS[0]!, "LinkCodeKind"));
    if (v.code !== undefined) {
      s.setText(0, v.code ?? "");
    }
    if (v.codeHash !== undefined) {
      s.setText(1, v.codeHash ?? "");
    }
    if (v.externalId !== undefined) {
      s.setText(2, v.externalId ?? "");
    }
    if (v.label !== undefined) {
      s.setText(3, v.label ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.RedeemCodeParams = {
      kind: fromOrd(A.LINK_CODE_KINDS, s.getUint16(0), "LinkCodeKind"),
    };
    const codeValue = s.getText(0);
    if (!(codeValue === "")) {
      out.code = codeValue;
    }
    const codeHashValue = s.getText(1);
    if (!(codeHashValue === "")) {
      out.codeHash = codeHashValue;
    }
    const externalIdValue = s.getText(2);
    if (!(externalIdValue === "")) {
      out.externalId = externalIdValue;
    }
    const labelValue = s.getText(3);
    if (!(labelValue === "")) {
      out.label = labelValue;
    }
    return out;
  },
};

/**
 * Wire codec for `CodeRedeemed` (0 data words, 1 pointers).
 *
 * @internal
 */
export const CodeRedeemedCodec: StructCodec<T.CodeRedeemed> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.CodeRedeemed = {
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `RedeemCodeReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const RedeemCodeReplyCodec: StructCodec<T.RedeemCodeReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          CodeRedeemedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("RedeemCodeReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: CodeRedeemedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("RedeemCodeReply", disc);
    }
  },
};

/**
 * Wire codec for `SocketFrame` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SocketFrameCodec: StructCodec<T.SocketFrame> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "text":
        s.setUint16(0, 0);
        s.setText(0, v.value ?? "");
        break;
      case "binary":
        s.setUint16(0, 1);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      default:
        throw unknownUnion("SocketFrame", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "text", value: s.getText(0) };
      case 1:
        return { kind: "binary", value: s.getData(0) };
      default:
        throw unknownUnion("SocketFrame", disc);
    }
  },
};

/**
 * Wire codec for `SocketHeader` (0 data words, 2 pointers).
 *
 * @internal
 */
export const SocketHeaderCodec: StructCodec<T.SocketHeader> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `SocketAutoResponse` (0 data words, 2 pointers).
 *
 * @internal
 */
export const SocketAutoResponseCodec: StructCodec<T.SocketAutoResponse> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.request != null) {
      SocketFrameCodec.write(s.initStruct(0, 1, 1), v.request, caps);
    }
    if (v.response != null) {
      SocketFrameCodec.write(s.initStruct(1, 1, 1), v.response, caps);
    }
  },
  read(s, caps) {
    return {
      request: SocketFrameCodec.read(s.getStruct(0, 1, 1), caps),
      response: SocketFrameCodec.read(s.getStruct(1, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for `SocketFrameMatch` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SocketFrameMatchCodec: StructCodec<T.SocketFrameMatch> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "exact":
        s.setUint16(0, 0);
        if (v.value != null) {
          SocketFrameCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "json":
        s.setUint16(0, 1);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("SocketFrameMatch", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "exact", value: SocketFrameCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "json", value: s.getText(0) };
      default:
        throw unknownUnion("SocketFrameMatch", disc);
    }
  },
};

/**
 * Wire codec for `SocketHeartbeat` (1 data words, 3 pointers).
 *
 * @internal
 */
export const SocketHeartbeatCodec: StructCodec<T.SocketHeartbeat> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.frame != null) {
      SocketFrameCodec.write(s.initStruct(0, 1, 1), v.frame, caps);
    }
    s.setUint32(0, v.intervalMs ?? 0);
    {
      const list = v.acks ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        SocketFrameMatchCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.requests ?? [];
      const items = s.initStructList(2, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        SocketFrameMatchCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      frame: SocketFrameCodec.read(s.getStruct(0, 1, 1), caps),
      intervalMs: s.getUint32(0),
      acks: s.getStructList(1, 1, 1).map((item) => SocketFrameMatchCodec.read(item, caps)),
      requests: s.getStructList(2, 1, 1).map((item) => SocketFrameMatchCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SocketConnectRequest` (0 data words, 7 pointers).
 *
 * @internal
 */
export const SocketConnectRequestCodec: StructCodec<T.SocketConnectRequest> = {
  dataWords: 0,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.url ?? "");
    s.setTextList(1, v.protocols ?? []);
    {
      const list = v.headers ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        SocketHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.autoResponses ?? [];
      const items = s.initStructList(3, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        SocketAutoResponseCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setData(4, v.attachment ?? EMPTY_BYTES);
    s.setDataList(5, v.trustAnchors ?? []);
    s.setText(6, v.serverName ?? "");
  },
  read(s, caps) {
    return {
      url: s.getText(0),
      protocols: s.getTextList(1),
      headers: s.getStructList(2, 0, 2).map((item) => SocketHeaderCodec.read(item, caps)),
      autoResponses: s.getStructList(3, 0, 2).map((item) => SocketAutoResponseCodec.read(item, caps)),
      attachment: s.getData(4),
      trustAnchors: s.getDataList(5),
      serverName: s.getText(6),
    };
  },
};

/**
 * Wire codec for `SocketInfo` (0 data words, 4 pointers).
 *
 * @internal
 */
export const SocketInfoCodec: StructCodec<T.SocketInfo> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.socket ?? "");
    s.setText(1, v.url ?? "");
    if (v.protocol !== undefined) {
      s.setText(2, v.protocol ?? "");
    }
    s.setData(3, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    const out: T.SocketInfo = {
      socket: s.getText(0),
      url: s.getText(1),
      attachment: s.getData(3),
    };
    const protocolValue = s.getText(2);
    if (!(protocolValue === "")) {
      out.protocol = protocolValue;
    }
    return out;
  },
};

/**
 * Wire codec for `SocketConnectReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SocketConnectReplyCodec: StructCodec<T.SocketConnectReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SocketInfoCodec.write(s.initStruct(0, 0, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SocketConnectReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SocketInfoCodec.read(s.getStruct(0, 0, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SocketConnectReply", disc);
    }
  },
};

/**
 * Wire codec for `SocketList` (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketListCodec: StructCodec<T.SocketList> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.sockets ?? [];
      const items = s.initStructList(0, list.length, 0, 4);
      for (let i = 0; i < items.length; i++) {
        SocketInfoCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      sockets: s.getStructList(0, 0, 4).map((item) => SocketInfoCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SocketListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SocketListReplyCodec: StructCodec<T.SocketListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SocketListCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SocketListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SocketListCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SocketListReply", disc);
    }
  },
};

/**
 * Wire codec for `SocketMessageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SocketMessageReplyCodec: StructCodec<T.SocketMessageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          SocketMessageOkCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("SocketMessageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: SocketMessageOkCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("SocketMessageReply", disc);
    }
  },
};

/**
 * Wire codec for `SocketMessageOk` (1 data words, 0 pointers).
 *
 * @internal
 */
export const SocketMessageOkCodec: StructCodec<T.SocketMessageOk> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.pollEvents ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      pollEvents: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `SocketMessage` (0 data words, 3 pointers).
 *
 * @internal
 */
export const SocketMessageCodec: StructCodec<T.SocketMessage> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.socket ?? "");
    if (v.frame != null) {
      SocketFrameCodec.write(s.initStruct(1, 1, 1), v.frame, caps);
    }
    s.setData(2, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      socket: s.getText(0),
      frame: SocketFrameCodec.read(s.getStruct(1, 1, 1), caps),
      attachment: s.getData(2),
    };
  },
};

/**
 * Wire codec for `SocketClosed` (1 data words, 3 pointers).
 *
 * @internal
 */
export const SocketClosedCodec: StructCodec<T.SocketClosed> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.socket ?? "");
    s.setUint16(0, v.code ?? 0);
    if (v.reason !== undefined) {
      s.setText(1, v.reason ?? "");
    }
    s.setBool(16, v.clean ?? false);
    s.setData(2, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    const out: T.SocketClosed = {
      socket: s.getText(0),
      code: s.getUint16(0),
      clean: s.getBool(16),
      attachment: s.getData(2),
    };
    const reasonValue = s.getText(1);
    if (!(reasonValue === "")) {
      out.reason = reasonValue;
    }
    return out;
  },
};

/**
 * Wire codec for `OriginHeader` (0 data words, 2 pointers).
 *
 * @internal
 */
export const OriginHeaderCodec: StructCodec<T.OriginHeader> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `OriginRequest` (0 data words, 4 pointers).
 *
 * @internal
 */
export const OriginRequestCodec: StructCodec<T.OriginRequest> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.method ?? "");
    s.setText(1, v.target ?? "");
    {
      const list = v.headers ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.clientAddress !== undefined) {
      s.setText(3, v.clientAddress ?? "");
    }
  },
  read(s, caps) {
    const out: T.OriginRequest = {
      method: s.getText(0),
      target: s.getText(1),
      headers: s.getStructList(2, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
    };
    const clientAddressValue = s.getText(3);
    if (!(clientAddressValue === "")) {
      out.clientAddress = clientAddressValue;
    }
    return out;
  },
};

/**
 * Wire codec for `OriginRefusal` (1 data words, 2 pointers).
 *
 * @internal
 */
export const OriginRefusalCodec: StructCodec<T.OriginRefusal> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setUint16(0, v.status ?? 0);
    {
      const list = v.headers ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        OriginHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setData(1, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      status: s.getUint16(0),
      headers: s.getStructList(0, 0, 2).map((item) => OriginHeaderCodec.read(item, caps)),
      body: s.getData(1),
    };
  },
};

/**
 * Wire codec for `OriginConnected` (1 data words, 1 pointers).
 *
 * @internal
 */
export const OriginConnectedCodec: StructCodec<T.OriginConnected> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "socket":
        s.setUint16(0, 0);
        if (v.value != null) {
          SocketInfoCodec.write(s.initStruct(0, 0, 4), v.value, caps);
        }
        break;
      case "refused":
        s.setUint16(0, 1);
        if (v.value != null) {
          OriginRefusalCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OriginConnected", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "socket", value: SocketInfoCodec.read(s.getStruct(0, 0, 4), caps) };
      case 1:
        return { kind: "refused", value: OriginRefusalCodec.read(s.getStruct(0, 1, 2), caps) };
      default:
        throw unknownUnion("OriginConnected", disc);
    }
  },
};

/**
 * Wire codec for `OriginConnectReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const OriginConnectReplyCodec: StructCodec<T.OriginConnectReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          OriginConnectedCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OriginConnectReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: OriginConnectedCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("OriginConnectReply", disc);
    }
  },
};

/**
 * Wire codec for `IngressStarted` (0 data words, 1 pointers).
 *
 * @internal
 */
export const IngressStartedCodec: StructCodec<T.IngressStarted> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.origin ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      origin: s.getText(0),
    };
  },
};

/**
 * Wire codec for `IngressStartReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const IngressStartReplyCodec: StructCodec<T.IngressStartReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          IngressStartedCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("IngressStartReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: IngressStartedCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("IngressStartReply", disc);
    }
  },
};

/**
 * Wire codec for `WebhookUrl` (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookUrlCodec: StructCodec<T.WebhookUrl> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.url !== undefined) {
      s.setText(0, v.url ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.WebhookUrl = {
    };
    const urlValue = s.getText(0);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WebhookUrlReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookUrlReplyCodec: StructCodec<T.WebhookUrlReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WebhookUrlCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WebhookUrlReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WebhookUrlCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WebhookUrlReply", disc);
    }
  },
};

/**
 * Wire codec for `WebhookPullRequest` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookPullRequestCodec: StructCodec<T.WebhookPullRequest> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint32(0, v.batchSize ?? 0);
    s.setUint32(1, v.visibilityTimeoutMs ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      batchSize: s.getUint32(0),
      visibilityTimeoutMs: s.getUint32(1),
    };
  },
};

/**
 * Wire codec for `WebhookHeader` (0 data words, 2 pointers).
 *
 * @internal
 */
export const WebhookHeaderCodec: StructCodec<T.WebhookHeader> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `WebhookDelivery` (2 data words, 3 pointers).
 *
 * @internal
 */
export const WebhookDeliveryCodec: StructCodec<T.WebhookDelivery> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.leaseId ?? "");
    s.setUint64(0, BigInt(v.receivedAtUnixMs ?? 0));
    s.setUint32(2, v.attempt ?? 0);
    {
      const list = v.headers ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        WebhookHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setData(2, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      leaseId: s.getText(0),
      receivedAtUnixMs: Number(s.getUint64(0)),
      attempt: s.getUint32(2),
      headers: s.getStructList(1, 0, 2).map((item) => WebhookHeaderCodec.read(item, caps)),
      body: s.getData(2),
    };
  },
};

/**
 * Wire codec for `WebhookPullPage` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookPullPageCodec: StructCodec<T.WebhookPullPage> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.deliveries ?? [];
      const items = s.initStructList(0, list.length, 2, 3);
      for (let i = 0; i < items.length; i++) {
        WebhookDeliveryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setBool(0, v.missed ?? false);
  },
  read(s, caps) {
    return {
      deliveries: s.getStructList(0, 2, 3).map((item) => WebhookDeliveryCodec.read(item, caps)),
      missed: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `WebhookPullReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookPullReplyCodec: StructCodec<T.WebhookPullReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WebhookPullPageCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WebhookPullReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WebhookPullPageCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WebhookPullReply", disc);
    }
  },
};

/**
 * Wire codec for `IngressHealth` (1 data words, 1 pointers).
 *
 * @internal
 */
export const IngressHealthCodec: StructCodec<T.IngressHealth> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.serving ?? false);
    if (v.detail !== undefined) {
      s.setText(0, v.detail ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.IngressHealth = {
      serving: s.getBool(0),
    };
    const detailValue = s.getText(0);
    if (!(detailValue === "")) {
      out.detail = detailValue;
    }
    return out;
  },
};

/**
 * Wire codec for `IngressHealthReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const IngressHealthReplyCodec: StructCodec<T.IngressHealthReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          IngressHealthCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("IngressHealthReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: IngressHealthCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("IngressHealthReply", disc);
    }
  },
};

/**
 * Wire codec for `WebhookAckRequest` (0 data words, 3 pointers).
 *
 * @internal
 */
export const WebhookAckRequestCodec: StructCodec<T.WebhookAckRequest> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setTextList(1, v.acks ?? []);
    s.setTextList(2, v.retries ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      acks: s.getTextList(1),
      retries: s.getTextList(2),
    };
  },
};

/**
 * Wire codec for `WebhookDelivered` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookDeliveredCodec: StructCodec<T.WebhookDelivered> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint32(0, v.waiting ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      waiting: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `WebhookRequest` (2 data words, 3 pointers).
 *
 * @internal
 */
export const WebhookRequestCodec: StructCodec<T.WebhookRequest> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.name ?? "");
    s.setUint64(0, BigInt(v.receivedAtUnixMs ?? 0));
    s.setUint64(1, BigInt(v.deadlineUnixMs ?? 0));
    {
      const list = v.headers ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        WebhookHeaderCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setData(2, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      name: s.getText(0),
      receivedAtUnixMs: Number(s.getUint64(0)),
      deadlineUnixMs: Number(s.getUint64(1)),
      headers: s.getStructList(1, 0, 2).map((item) => WebhookHeaderCodec.read(item, caps)),
      body: s.getData(2),
    };
  },
};

/**
 * Wire codec for `WebhookResponse` (1 data words, 2 pointers).
 *
 * @internal
 */
export const WebhookResponseCodec: StructCodec<T.WebhookResponse> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, v.status ?? 0);
    if (v.contentType !== undefined) {
      s.setText(0, v.contentType ?? "");
    }
    s.setData(1, v.body ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    const out: T.WebhookResponse = {
      status: s.getUint16(0),
      body: s.getData(1),
    };
    const contentTypeValue = s.getText(0);
    if (!(contentTypeValue === "")) {
      out.contentType = contentTypeValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WebhookRespondReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookRespondReplyCodec: StructCodec<T.WebhookRespondReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WebhookResponseCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WebhookRespondReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WebhookResponseCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WebhookRespondReply", disc);
    }
  },
};

/**
 * Wire codec for `ProvisionGrant` (2 data words, 1 pointers).
 *
 * @internal
 */
export const ProvisionGrantCodec: StructCodec<T.ProvisionGrant> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.PROVISION_GRANT_KINDS, v.kind ?? A.PROVISION_GRANT_KINDS[0]!, "ProvisionGrantKind"));
    if (v.token !== undefined) {
      s.setText(0, v.token ?? "");
    }
    if (v.expiresAtUnixMs !== undefined) {
      s.setUint64(1, BigInt(v.expiresAtUnixMs ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ProvisionGrant = {
      kind: fromOrd(A.PROVISION_GRANT_KINDS, s.getUint16(0), "ProvisionGrantKind"),
    };
    const tokenValue = s.getText(0);
    if (!(tokenValue === "")) {
      out.token = tokenValue;
    }
    const expiresAtUnixMsValue = Number(s.getUint64(1));
    if (!(expiresAtUnixMsValue === 0)) {
      out.expiresAtUnixMs = expiresAtUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ProvisionRequest` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ProvisionRequestCodec: StructCodec<T.ProvisionRequest> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.grant != null) {
      ProvisionGrantCodec.write(s.initStruct(0, 2, 1), v.grant, caps);
    }
    s.setText(1, v.inputsJson ?? "");
  },
  read(s, caps) {
    return {
      grant: ProvisionGrantCodec.read(s.getStruct(0, 2, 1), caps),
      inputsJson: s.getText(1),
    };
  },
};

/**
 * Wire codec for `ProvisionedSecret` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ProvisionedSecretCodec: StructCodec<T.ProvisionedSecret> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.value ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      value: s.getText(1),
    };
  },
};

/**
 * Wire codec for `Provisioned` (0 data words, 3 pointers).
 *
 * @internal
 */
export const ProvisionedCodec: StructCodec<T.Provisioned> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.settingsJson ?? "");
    {
      const list = v.secrets ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ProvisionedSecretCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(2, v.summary ?? []);
  },
  read(s, caps) {
    return {
      settingsJson: s.getText(0),
      secrets: s.getStructList(1, 0, 2).map((item) => ProvisionedSecretCodec.read(item, caps)),
      summary: s.getTextList(2),
    };
  },
};

/**
 * Wire codec for `ProvisionReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ProvisionReplyCodec: StructCodec<T.ProvisionReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ProvisionedCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ProvisionReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ProvisionedCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ProvisionReply", disc);
    }
  },
};

/**
 * Wire codec for `RefreshCredentialsParams` (1 data words, 3 pointers).
 *
 * @internal
 */
export const RefreshCredentialsParamsCodec: StructCodec<T.RefreshCredentialsParams> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    s.setData(1, v.credentials ?? EMPTY_BYTES);
    if (v.sourceConfig != null) {
      ExtensibleConfigCodec.write(s.initStruct(2, 1, 2), v.sourceConfig, caps);
    }
    s.setUint64(0, BigInt(v.refreshWithinMs ?? 0));
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credentials: s.getData(1),
      sourceConfig: ExtensibleConfigCodec.read(s.getStruct(2, 1, 2), caps),
      refreshWithinMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `RefreshCredentialsResult` (1 data words, 1 pointers).
 *
 * @internal
 */
export const RefreshCredentialsResultCodec: StructCodec<T.RefreshCredentialsResult> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.refreshedCredentials !== undefined) {
      s.setData(0, v.refreshedCredentials ?? EMPTY_BYTES);
    }
    if (v.validUntilUnixMs !== undefined) {
      s.setUint64(0, BigInt(v.validUntilUnixMs ?? 0));
    }
  },
  read(s, caps) {
    void caps;
    const out: T.RefreshCredentialsResult = {
    };
    const refreshedCredentialsValue = s.getData(0);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    const validUntilUnixMsValue = Number(s.getUint64(0));
    if (!(validUntilUnixMsValue === 0)) {
      out.validUntilUnixMs = validUntilUnixMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `RefreshCredentialsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const RefreshCredentialsReplyCodec: StructCodec<T.RefreshCredentialsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          RefreshCredentialsResultCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("RefreshCredentialsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: RefreshCredentialsResultCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("RefreshCredentialsReply", disc);
    }
  },
};

/**
 * Wire codec for `DeprovisionRequest` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DeprovisionRequestCodec: StructCodec<T.DeprovisionRequest> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.grant != null) {
      ProvisionGrantCodec.write(s.initStruct(0, 2, 1), v.grant, caps);
    }
  },
  read(s, caps) {
    return {
      grant: ProvisionGrantCodec.read(s.getStruct(0, 2, 1), caps),
    };
  },
};

/**
 * Wire codec for `EventPollParams` (1 data words, 0 pointers).
 *
 * @internal
 */
export const EventPollParamsCodec: StructCodec<T.EventPollParams> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.ackFollows ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      ackFollows: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `EventAckParams` (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventAckParamsCodec: StructCodec<T.EventAckParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.externalUserIds ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      externalUserIds: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for `ListeningSessionsParams` (0 data words, 1 pointers).
 *
 * @internal
 */
export const ListeningSessionsParamsCodec: StructCodec<T.ListeningSessionsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.cursor ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      cursor: s.getText(0),
    };
  },
};

/**
 * Wire codec for `ListeningSession` (3 data words, 4 pointers).
 *
 * @internal
 */
export const ListeningSessionCodec: StructCodec<T.ListeningSession> = {
  dataWords: 3,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.sessionId ?? "");
    s.setText(1, v.externalUserId ?? "");
    if (v.asin !== undefined) {
      s.setText(2, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(3, v.isbn ?? "");
    }
    s.setUint64(0, BigInt(v.startedAtUnixMs ?? 0));
    s.setUint64(1, BigInt(v.endedAtUnixMs ?? 0));
    s.setFloat64(2, v.listenedSeconds ?? 0);
  },
  read(s, caps) {
    void caps;
    const out: T.ListeningSession = {
      sessionId: s.getText(0),
      externalUserId: s.getText(1),
      startedAtUnixMs: Number(s.getUint64(0)),
      endedAtUnixMs: Number(s.getUint64(1)),
      listenedSeconds: s.getFloat64(2),
    };
    const asinValue = s.getText(2);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(3);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ListeningSessionsResult` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ListeningSessionsResultCodec: StructCodec<T.ListeningSessionsResult> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.items ?? [];
      const items = s.initStructList(0, list.length, 3, 4);
      for (let i = 0; i < items.length; i++) {
        ListeningSessionCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.cursor ?? "");
    s.setBool(0, v.more ?? false);
  },
  read(s, caps) {
    return {
      items: s.getStructList(0, 3, 4).map((item) => ListeningSessionCodec.read(item, caps)),
      cursor: s.getText(1),
      more: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `ListeningSessionsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ListeningSessionsReplyCodec: StructCodec<T.ListeningSessionsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ListeningSessionsResultCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ListeningSessionsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ListeningSessionsResultCodec.read(s.getStruct(0, 1, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ListeningSessionsReply", disc);
    }
  },
};

/**
 * Wire codec for `ObservabilityBatch` (5 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityBatchCodec: StructCodec<T.ObservabilityBatch> = {
  dataWords: 5,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.OBSERVABILITY_SIGNALS, v.signal ?? A.OBSERVABILITY_SIGNALS[0]!, "ObservabilitySignal"));
    s.setUint16(1, ord(A.OBSERVABILITY_ENCODINGS, v.encoding ?? A.OBSERVABILITY_ENCODINGS[0]!, "ObservabilityEncoding"));
    s.setData(0, v.body ?? EMPTY_BYTES);
    s.setUint32(1, v.recordCount ?? 0);
    s.setUint32(2, v.attempt ?? 0);
    if (v.droppedRecords !== undefined) {
      s.setUint64(2, BigInt(v.droppedRecords ?? 0));
    }
    s.setUint16(6, ord(A.METRICS_TEMPORALITYS, v.temporality ?? A.METRICS_TEMPORALITYS[0]!, "MetricsTemporality"));
    s.setUint64(3, BigInt(v.firstTimeUnixNano ?? 0));
    s.setUint64(4, BigInt(v.lastTimeUnixNano ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.ObservabilityBatch = {
      signal: fromOrd(A.OBSERVABILITY_SIGNALS, s.getUint16(0), "ObservabilitySignal"),
      encoding: fromOrd(A.OBSERVABILITY_ENCODINGS, s.getUint16(1), "ObservabilityEncoding"),
      body: s.getData(0),
      recordCount: s.getUint32(1),
      attempt: s.getUint32(2),
      temporality: fromOrd(A.METRICS_TEMPORALITYS, s.getUint16(6), "MetricsTemporality"),
      firstTimeUnixNano: s.getUint64(3),
      lastTimeUnixNano: s.getUint64(4),
    };
    const droppedRecordsValue = Number(s.getUint64(2));
    if (!(droppedRecordsValue === 0)) {
      out.droppedRecords = droppedRecordsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ObservabilityPartial` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityPartialCodec: StructCodec<T.ObservabilityPartial> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.rejectedRecords ?? 0));
    if (v.message !== undefined) {
      s.setText(0, v.message ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ObservabilityPartial = {
      rejectedRecords: Number(s.getUint64(0)),
    };
    const messageValue = s.getText(0);
    if (!(messageValue === "")) {
      out.message = messageValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ObservabilityRetry` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityRetryCodec: StructCodec<T.ObservabilityRetry> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.retryAfterMs !== undefined) {
      s.setUint32(0, v.retryAfterMs ?? 0);
    }
    if (v.message !== undefined) {
      s.setText(0, v.message ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ObservabilityRetry = {
    };
    const retryAfterMsValue = s.getUint32(0);
    if (!(retryAfterMsValue === 0)) {
      out.retryAfterMs = retryAfterMsValue;
    }
    const messageValue = s.getText(0);
    if (!(messageValue === "")) {
      out.message = messageValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ObservabilityOutcome` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityOutcomeCodec: StructCodec<T.ObservabilityOutcome> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        break;
      case "partial":
        s.setUint16(0, 1);
        if (v.value != null) {
          ObservabilityPartialCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "retry":
        s.setUint16(0, 2);
        if (v.value != null) {
          ObservabilityRetryCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "failed":
        s.setUint16(0, 3);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("ObservabilityOutcome", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok" };
      case 1:
        return { kind: "partial", value: ObservabilityPartialCodec.read(s.getStruct(0, 1, 1), caps) };
      case 2:
        return { kind: "retry", value: ObservabilityRetryCodec.read(s.getStruct(0, 1, 1), caps) };
      case 3:
        return { kind: "failed", value: s.getText(0) };
      default:
        throw unknownUnion("ObservabilityOutcome", disc);
    }
  },
};

/**
 * Wire codec for `ObservabilityReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityReplyCodec: StructCodec<T.ObservabilityReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ObservabilityOutcomeCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ObservabilityReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ObservabilityOutcomeCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ObservabilityReply", disc);
    }
  },
};

/**
 * Wire codec for `ObservabilityQuery` (3 data words, 4 pointers).
 *
 * @internal
 */
export const ObservabilityQueryCodec: StructCodec<T.ObservabilityQuery> = {
  dataWords: 3,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.sql ?? "");
    s.setUint64(0, BigInt(v.startTimeUnixNano ?? 0));
    s.setUint64(1, BigInt(v.endTimeUnixNano ?? 0));
    s.setUint32(4, v.maxRows ?? 0);
    {
      const list = v.extraRows ?? [];
      const items = s.initStructList(1, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ObservabilityHotTableCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(2, v.skipKeys ?? []);
    s.setTextList(3, v.pagedOutKeys ?? []);
  },
  read(s, caps) {
    return {
      sql: s.getText(0),
      startTimeUnixNano: s.getUint64(0),
      endTimeUnixNano: s.getUint64(1),
      maxRows: s.getUint32(4),
      extraRows: s.getStructList(1, 0, 2).map((item) => ObservabilityHotTableCodec.read(item, caps)),
      skipKeys: s.getTextList(2),
      pagedOutKeys: s.getTextList(3),
    };
  },
};

/**
 * Wire codec for `ObservabilityHotRequest` (3 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityHotRequestCodec: StructCodec<T.ObservabilityHotRequest> = {
  dataWords: 3,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.tables ?? []);
    s.setUint64(0, BigInt(v.startTimeUnixNano ?? 0));
    s.setUint64(1, BigInt(v.endTimeUnixNano ?? 0));
    s.setUint32(4, v.maxBytes ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      tables: s.getTextList(0),
      startTimeUnixNano: s.getUint64(0),
      endTimeUnixNano: s.getUint64(1),
      maxBytes: s.getUint32(4),
    };
  },
};

/**
 * Wire codec for `ObservabilityHotTable` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ObservabilityHotTableCodec: StructCodec<T.ObservabilityHotTable> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setData(1, v.parquet ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      parquet: s.getData(1),
    };
  },
};

/**
 * Wire codec for `ObservabilityHotRows` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ObservabilityHotRowsCodec: StructCodec<T.ObservabilityHotRows> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.tables ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        ObservabilityHotTableCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(1, v.skipKeys ?? []);
  },
  read(s, caps) {
    return {
      tables: s.getStructList(0, 0, 2).map((item) => ObservabilityHotTableCodec.read(item, caps)),
      skipKeys: s.getTextList(1),
    };
  },
};

/**
 * Wire codec for `ObservabilityHotReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityHotReplyCodec: StructCodec<T.ObservabilityHotReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "rows":
        s.setUint16(0, 0);
        if (v.value != null) {
          ObservabilityHotRowsCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "pagedOut":
        s.setUint16(0, 1);
        break;
      case "err":
        s.setUint16(0, 2);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "pagedOutFiles":
        s.setUint16(0, 3);
        if (v.value != null) {
          ObservabilityPagedOutFilesCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ObservabilityHotReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "rows", value: ObservabilityHotRowsCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "pagedOut" };
      case 2:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      case 3:
        return { kind: "pagedOutFiles", value: ObservabilityPagedOutFilesCodec.read(s.getStruct(0, 0, 1), caps) };
      default:
        throw unknownUnion("ObservabilityHotReply", disc);
    }
  },
};

/**
 * Wire codec for `ObservabilityPagedOutFiles` (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityPagedOutFilesCodec: StructCodec<T.ObservabilityPagedOutFiles> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for `ObservabilityRows` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ObservabilityRowsCodec: StructCodec<T.ObservabilityRows> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.columns ?? []);
    s.setData(1, v.rows ?? EMPTY_BYTES);
    s.setBool(0, v.truncated ?? false);
    s.setTextList(2, v.omittedKeys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      columns: s.getTextList(0),
      rows: s.getData(1),
      truncated: s.getBool(0),
      omittedKeys: s.getTextList(2),
    };
  },
};

/**
 * Wire codec for `ObservabilityQueryReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityQueryReplyCodec: StructCodec<T.ObservabilityQueryReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ObservabilityRowsCodec.write(s.initStruct(0, 1, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ObservabilityQueryReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ObservabilityRowsCodec.read(s.getStruct(0, 1, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ObservabilityQueryReply", disc);
    }
  },
};

/**
 * Wire codec for `PersonalFields` (1 data words, 0 pointers).
 *
 * @internal
 */
export const PersonalFieldsCodec: StructCodec<T.PersonalFields> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.position ?? false);
    s.setBool(1, v.finished ?? false);
    s.setBool(2, v.ratings ?? false);
    s.setBool(3, v.review ?? false);
    s.setBool(4, v.readingStatus ?? false);
    s.setBool(5, v.readingDates ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      position: s.getBool(0),
      finished: s.getBool(1),
      ratings: s.getBool(2),
      review: s.getBool(3),
      readingStatus: s.getBool(4),
      readingDates: s.getBool(5),
    };
  },
};

/**
 * Wire codec for `ReadPersonalStateParams` (0 data words, 7 pointers).
 *
 * @internal
 */
export const ReadPersonalStateParamsCodec: StructCodec<T.ReadPersonalStateParams> = {
  dataWords: 0,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(1, 1, 2), v.credential, caps);
    }
    s.setTextList(2, v.productIds ?? []);
    s.setText(3, v.syncToken ?? "");
    s.setText(4, v.cursor ?? "");
    if (v.fields != null) {
      PersonalFieldsCodec.write(s.initStruct(5, 1, 0), v.fields, caps);
    }
    {
      const list = v.titles ?? [];
      const items = s.initStructList(6, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        PersonalTitleRefCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(1, 1, 2), caps),
      productIds: s.getTextList(2),
      syncToken: s.getText(3),
      cursor: s.getText(4),
      fields: PersonalFieldsCodec.read(s.getStruct(5, 1, 0), caps),
      titles: s.getStructList(6, 0, 3).map((item) => PersonalTitleRefCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `PersonalStateEntry` (11 data words, 6 pointers).
 *
 * @internal
 */
export const PersonalStateEntryCodec: StructCodec<T.PersonalStateEntry> = {
  dataWords: 11,
  pointerCount: 6,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    if (v.positionMs !== undefined) {
      s.setUint64(0, BigInt(v.positionMs ?? 0));
    }
    if (v.positionChangedAtUnixMs !== undefined) {
      s.setUint64(1, BigInt(v.positionChangedAtUnixMs ?? 0));
    }
    if (v.runtimeMs !== undefined) {
      s.setUint64(2, BigInt(v.runtimeMs ?? 0));
    }
    s.setUint16(12, ord(A.FINISHED_STATES, v.finished ?? A.FINISHED_STATES[0]!, "FinishedState"));
    if (v.finishedChangedAtUnixMs !== undefined) {
      s.setUint64(4, BigInt(v.finishedChangedAtUnixMs ?? 0));
    }
    if (v.ratingOverall !== undefined) {
      s.setUint32(7, v.ratingOverall ?? 0);
    }
    if (v.ratingPerformance !== undefined) {
      s.setUint32(10, v.ratingPerformance ?? 0);
    }
    if (v.ratingStory !== undefined) {
      s.setUint32(11, v.ratingStory ?? 0);
    }
    if (v.ratingsChangedAtUnixMs !== undefined) {
      s.setUint64(6, BigInt(v.ratingsChangedAtUnixMs ?? 0));
    }
    if (v.reviewTitle !== undefined) {
      s.setText(1, v.reviewTitle ?? "");
    }
    if (v.reviewText !== undefined) {
      s.setText(2, v.reviewText ?? "");
    }
    if (v.reviewChangedAtUnixMs !== undefined) {
      s.setUint64(7, BigInt(v.reviewChangedAtUnixMs ?? 0));
    }
    if (v.ratingSteps !== undefined) {
      s.setUint32(16, v.ratingSteps ?? 0);
    }
    s.setUint16(13, ord(A.READING_STATUSS, v.readingStatus ?? A.READING_STATUSS[0]!, "ReadingStatus"));
    if (v.readingStatusChangedAtUnixMs !== undefined) {
      s.setUint64(9, BigInt(v.readingStatusChangedAtUnixMs ?? 0));
    }
    if (v.startedOn !== undefined) {
      s.setText(3, v.startedOn ?? "");
    }
    if (v.finishedOn !== undefined) {
      s.setText(4, v.finishedOn ?? "");
    }
    if (v.readingDatesChangedAtUnixMs !== undefined) {
      s.setUint64(10, BigInt(v.readingDatesChangedAtUnixMs ?? 0));
    }
    if (v.storeRef !== undefined) {
      s.setText(5, v.storeRef ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PersonalStateEntry = {
      productId: s.getText(0),
      finished: fromOrd(A.FINISHED_STATES, s.getUint16(12), "FinishedState"),
      readingStatus: fromOrd(A.READING_STATUSS, s.getUint16(13), "ReadingStatus"),
    };
    const positionMsValue = Number(s.getUint64(0));
    if (!(positionMsValue === 0)) {
      out.positionMs = positionMsValue;
    }
    const positionChangedAtUnixMsValue = Number(s.getUint64(1));
    if (!(positionChangedAtUnixMsValue === 0)) {
      out.positionChangedAtUnixMs = positionChangedAtUnixMsValue;
    }
    const runtimeMsValue = Number(s.getUint64(2));
    if (!(runtimeMsValue === 0)) {
      out.runtimeMs = runtimeMsValue;
    }
    const finishedChangedAtUnixMsValue = Number(s.getUint64(4));
    if (!(finishedChangedAtUnixMsValue === 0)) {
      out.finishedChangedAtUnixMs = finishedChangedAtUnixMsValue;
    }
    const ratingOverallValue = s.getUint32(7);
    if (!(ratingOverallValue === 0)) {
      out.ratingOverall = ratingOverallValue;
    }
    const ratingPerformanceValue = s.getUint32(10);
    if (!(ratingPerformanceValue === 0)) {
      out.ratingPerformance = ratingPerformanceValue;
    }
    const ratingStoryValue = s.getUint32(11);
    if (!(ratingStoryValue === 0)) {
      out.ratingStory = ratingStoryValue;
    }
    const ratingsChangedAtUnixMsValue = Number(s.getUint64(6));
    if (!(ratingsChangedAtUnixMsValue === 0)) {
      out.ratingsChangedAtUnixMs = ratingsChangedAtUnixMsValue;
    }
    const reviewTitleValue = s.getText(1);
    if (!(reviewTitleValue === "")) {
      out.reviewTitle = reviewTitleValue;
    }
    const reviewTextValue = s.getText(2);
    if (!(reviewTextValue === "")) {
      out.reviewText = reviewTextValue;
    }
    const reviewChangedAtUnixMsValue = Number(s.getUint64(7));
    if (!(reviewChangedAtUnixMsValue === 0)) {
      out.reviewChangedAtUnixMs = reviewChangedAtUnixMsValue;
    }
    const ratingStepsValue = s.getUint32(16);
    if (!(ratingStepsValue === 0)) {
      out.ratingSteps = ratingStepsValue;
    }
    const readingStatusChangedAtUnixMsValue = Number(s.getUint64(9));
    if (!(readingStatusChangedAtUnixMsValue === 0)) {
      out.readingStatusChangedAtUnixMs = readingStatusChangedAtUnixMsValue;
    }
    const startedOnValue = s.getText(3);
    if (!(startedOnValue === "")) {
      out.startedOn = startedOnValue;
    }
    const finishedOnValue = s.getText(4);
    if (!(finishedOnValue === "")) {
      out.finishedOn = finishedOnValue;
    }
    const readingDatesChangedAtUnixMsValue = Number(s.getUint64(10));
    if (!(readingDatesChangedAtUnixMsValue === 0)) {
      out.readingDatesChangedAtUnixMs = readingDatesChangedAtUnixMsValue;
    }
    const storeRefValue = s.getText(5);
    if (!(storeRefValue === "")) {
      out.storeRef = storeRefValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ReadPersonalStateResult` (0 data words, 4 pointers).
 *
 * @internal
 */
export const ReadPersonalStateResultCodec: StructCodec<T.ReadPersonalStateResult> = {
  dataWords: 0,
  pointerCount: 4,
  write(s, v, caps) {
    {
      const list = v.entries ?? [];
      const items = s.initStructList(0, list.length, 11, 6);
      for (let i = 0; i < items.length; i++) {
        PersonalStateEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    s.setText(2, v.syncToken ?? "");
    if (v.refreshedCredentials !== undefined) {
      s.setData(3, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out: T.ReadPersonalStateResult = {
      entries: s.getStructList(0, 11, 6).map((item) => PersonalStateEntryCodec.read(item, caps)),
      nextCursor: s.getText(1),
      syncToken: s.getText(2),
    };
    const refreshedCredentialsValue = s.getData(3);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ReadPersonalStateReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ReadPersonalStateReplyCodec: StructCodec<T.ReadPersonalStateReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ReadPersonalStateResultCodec.write(s.initStruct(0, 0, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ReadPersonalStateReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ReadPersonalStateResultCodec.read(s.getStruct(0, 0, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ReadPersonalStateReply", disc);
    }
  },
};

/**
 * Wire codec for `ListWantedTitlesParams` (0 data words, 3 pointers).
 *
 * @internal
 */
export const ListWantedTitlesParamsCodec: StructCodec<T.ListWantedTitlesParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(1, 1, 2), v.credential, caps);
    }
    s.setText(2, v.cursor ?? "");
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(1, 1, 2), caps),
      cursor: s.getText(2),
    };
  },
};

/**
 * Wire codec for `WantedTitle` (0 data words, 6 pointers).
 *
 * @internal
 */
export const WantedTitleCodec: StructCodec<T.WantedTitle> = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    s.setText(0, v.storeRef ?? "");
    s.setText(1, v.title ?? "");
    s.setTextList(2, v.authors ?? []);
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.otherIdentifiers ?? [];
      const items = s.initStructList(4, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.coverUrl !== undefined) {
      s.setText(5, v.coverUrl ?? "");
    }
  },
  read(s, caps) {
    const out: T.WantedTitle = {
      storeRef: s.getText(0),
      title: s.getText(1),
      authors: s.getTextList(2),
      identifiers: s.getStructList(3, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      otherIdentifiers: s.getStructList(4, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
    };
    const coverUrlValue = s.getText(5);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WantedTitles` (0 data words, 3 pointers).
 *
 * @internal
 */
export const WantedTitlesCodec: StructCodec<T.WantedTitles> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    {
      const list = v.titles ?? [];
      const items = s.initStructList(0, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        WantedTitleCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(1, v.nextCursor ?? "");
    if (v.refreshedCredentials !== undefined) {
      s.setData(2, v.refreshedCredentials ?? EMPTY_BYTES);
    }
  },
  read(s, caps) {
    const out: T.WantedTitles = {
      titles: s.getStructList(0, 0, 6).map((item) => WantedTitleCodec.read(item, caps)),
      nextCursor: s.getText(1),
    };
    const refreshedCredentialsValue = s.getData(2);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WantedTitlesReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WantedTitlesReplyCodec: StructCodec<T.WantedTitlesReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WantedTitlesCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WantedTitlesReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WantedTitlesCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WantedTitlesReply", disc);
    }
  },
};

/**
 * Wire codec for `PersonalStateChange` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PersonalStateChangeCodec: StructCodec<T.PersonalStateChange> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.fields != null) {
      PersonalFieldsCodec.write(s.initStruct(0, 1, 0), v.fields, caps);
    }
    if (v.entry != null) {
      PersonalStateEntryCodec.write(s.initStruct(1, 11, 6), v.entry, caps);
    }
  },
  read(s, caps) {
    return {
      fields: PersonalFieldsCodec.read(s.getStruct(0, 1, 0), caps),
      entry: PersonalStateEntryCodec.read(s.getStruct(1, 11, 6), caps),
    };
  },
};

/**
 * Wire codec for `WritePersonalStateParams` (0 data words, 3 pointers).
 *
 * @internal
 */
export const WritePersonalStateParamsCodec: StructCodec<T.WritePersonalStateParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.accountId ?? "");
    if (v.credential != null) {
      AccountCredentialCodec.write(s.initStruct(1, 1, 2), v.credential, caps);
    }
    {
      const list = v.changes ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PersonalStateChangeCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      accountId: s.getText(0),
      credential: AccountCredentialCodec.read(s.getStruct(1, 1, 2), caps),
      changes: s.getStructList(2, 0, 2).map((item) => PersonalStateChangeCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `PersonalWriteOutcome` (1 data words, 3 pointers).
 *
 * @internal
 */
export const PersonalWriteOutcomeCodec: StructCodec<T.PersonalWriteOutcome> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.productId ?? "");
    s.setUint16(0, ord(A.PERSONAL_WRITE_STATUSS, v.status ?? A.PERSONAL_WRITE_STATUSS[0]!, "PersonalWriteStatus"));
    if (v.code !== undefined) {
      s.setText(1, v.code ?? "");
    }
    if (v.message !== undefined) {
      s.setText(2, v.message ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.PersonalWriteOutcome = {
      productId: s.getText(0),
      status: fromOrd(A.PERSONAL_WRITE_STATUSS, s.getUint16(0), "PersonalWriteStatus"),
    };
    const codeValue = s.getText(1);
    if (!(codeValue === "")) {
      out.code = codeValue;
    }
    const messageValue = s.getText(2);
    if (!(messageValue === "")) {
      out.message = messageValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WritePersonalStateResult` (1 data words, 4 pointers).
 *
 * @internal
 */
export const WritePersonalStateResultCodec: StructCodec<T.WritePersonalStateResult> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    {
      const list = v.outcomes ?? [];
      const items = s.initStructList(0, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        PersonalWriteOutcomeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.refreshedCredentials !== undefined) {
      s.setData(1, v.refreshedCredentials ?? EMPTY_BYTES);
    }
    if (v.stopCode !== undefined) {
      s.setText(2, v.stopCode ?? "");
    }
    if (v.stopMessage !== undefined) {
      s.setText(3, v.stopMessage ?? "");
    }
    if (v.stopRetryAfterMs !== undefined) {
      s.setUint64(0, BigInt(v.stopRetryAfterMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.WritePersonalStateResult = {
      outcomes: s.getStructList(0, 1, 3).map((item) => PersonalWriteOutcomeCodec.read(item, caps)),
    };
    const refreshedCredentialsValue = s.getData(1);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    const stopCodeValue = s.getText(2);
    if (!(stopCodeValue === "")) {
      out.stopCode = stopCodeValue;
    }
    const stopMessageValue = s.getText(3);
    if (!(stopMessageValue === "")) {
      out.stopMessage = stopMessageValue;
    }
    const stopRetryAfterMsValue = Number(s.getUint64(0));
    if (!(stopRetryAfterMsValue === 0)) {
      out.stopRetryAfterMs = stopRetryAfterMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `WritePersonalStateReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const WritePersonalStateReplyCodec: StructCodec<T.WritePersonalStateReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          WritePersonalStateResultCodec.write(s.initStruct(0, 1, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("WritePersonalStateReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: WritePersonalStateResultCodec.read(s.getStruct(0, 1, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("WritePersonalStateReply", disc);
    }
  },
};

/**
 * Wire codec for `BookSearch` (1 data words, 3 pointers).
 *
 * @internal
 */
export const BookSearchCodec: StructCodec<T.BookSearch> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    if (v.query !== undefined) {
      s.setText(0, v.query ?? "");
    }
    if (v.forPatron !== undefined) {
      s.setText(1, v.forPatron ?? "");
    }
    if (v.cursor !== undefined) {
      s.setText(2, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.BookSearch = {
    };
    const queryValue = s.getText(0);
    if (!(queryValue === "")) {
      out.query = queryValue;
    }
    const forPatronValue = s.getText(1);
    if (!(forPatronValue === "")) {
      out.forPatron = forPatronValue;
    }
    const cursorValue = s.getText(2);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `BookSummary` (3 data words, 5 pointers).
 *
 * @internal
 */
export const BookSummaryCodec: StructCodec<T.BookSummary> = {
  dataWords: 3,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.workId ?? "");
    s.setUint16(0, ord(A.WORK_KINDS, v.kind ?? A.WORK_KINDS[0]!, "WorkKind"));
    s.setText(1, v.title ?? "");
    if (v.authors !== undefined) {
      s.setText(2, v.authors ?? "");
    }
    if (v.series !== undefined) {
      s.setText(3, v.series ?? "");
    }
    if (v.seriesPosition !== undefined) {
      s.setText(4, v.seriesPosition ?? "");
    }
    if (v.lengthMinutes !== undefined) {
      s.setUint64(1, BigInt(v.lengthMinutes ?? 0));
    }
    s.setUint64(2, BigInt(v.addedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.BookSummary = {
      workId: s.getText(0),
      kind: fromOrd(A.WORK_KINDS, s.getUint16(0), "WorkKind"),
      title: s.getText(1),
      addedAtUnixMs: Number(s.getUint64(2)),
    };
    const authorsValue = s.getText(2);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const seriesValue = s.getText(3);
    if (!(seriesValue === "")) {
      out.series = seriesValue;
    }
    const seriesPositionValue = s.getText(4);
    if (!(seriesPositionValue === "")) {
      out.seriesPosition = seriesPositionValue;
    }
    const lengthMinutesValue = Number(s.getUint64(1));
    if (!(lengthMinutesValue === 0)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    return out;
  },
};

/**
 * Wire codec for `BookPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const BookPageCodec: StructCodec<T.BookPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.books ?? [];
      const items = s.initStructList(0, list.length, 3, 5);
      for (let i = 0; i < items.length; i++) {
        BookSummaryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.BookPage = {
      books: s.getStructList(0, 3, 5).map((item) => BookSummaryCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `BookPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const BookPageReplyCodec: StructCodec<T.BookPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          BookPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("BookPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: BookPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("BookPageReply", disc);
    }
  },
};

/**
 * Wire codec for `BookLookup` (0 data words, 2 pointers).
 *
 * @internal
 */
export const BookLookupCodec: StructCodec<T.BookLookup> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    if (v.forPatron !== undefined) {
      s.setText(1, v.forPatron ?? "");
    }
  },
  read(s, caps) {
    const out: T.BookLookup = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
    };
    const forPatronValue = s.getText(1);
    if (!(forPatronValue === "")) {
      out.forPatron = forPatronValue;
    }
    return out;
  },
};

/**
 * Wire codec for `LibraryEdition` (2 data words, 7 pointers).
 *
 * @internal
 */
export const LibraryEditionCodec: StructCodec<T.LibraryEdition> = {
  dataWords: 2,
  pointerCount: 7,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.editionId ?? "");
    s.setText(1, v.title ?? "");
    s.setUint16(0, ord(A.MEDIA_KINDS, v.mediaKind ?? A.MEDIA_KINDS[0]!, "MediaKind"));
    if (v.language !== undefined) {
      s.setText(2, v.language ?? "");
    }
    if (v.durationMinutes !== undefined) {
      s.setUint64(1, BigInt(v.durationMinutes ?? 0));
    }
    if (v.publishedAt !== undefined) {
      s.setText(3, v.publishedAt ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(4, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(5, v.isbn ?? "");
    }
    if (v.coverUrl !== undefined) {
      s.setText(6, v.coverUrl ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.LibraryEdition = {
      editionId: s.getText(0),
      title: s.getText(1),
      mediaKind: fromOrd(A.MEDIA_KINDS, s.getUint16(0), "MediaKind"),
    };
    const languageValue = s.getText(2);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    const durationMinutesValue = Number(s.getUint64(1));
    if (!(durationMinutesValue === 0)) {
      out.durationMinutes = durationMinutesValue;
    }
    const publishedAtValue = s.getText(3);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const asinValue = s.getText(4);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(5);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    const coverUrlValue = s.getText(6);
    if (!(coverUrlValue === "")) {
      out.coverUrl = coverUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `LibraryName` (1 data words, 2 pointers).
 *
 * @internal
 */
export const LibraryNameCodec: StructCodec<T.LibraryName> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.LIBRARY_NAME_KINDS, v.kind ?? A.LIBRARY_NAME_KINDS[0]!, "LibraryNameKind"));
    s.setText(0, v.id ?? "");
    s.setText(1, v.name ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      kind: fromOrd(A.LIBRARY_NAME_KINDS, s.getUint16(0), "LibraryNameKind"),
      id: s.getText(0),
      name: s.getText(1),
    };
  },
};

/**
 * Wire codec for `LibraryBook` (1 data words, 8 pointers).
 *
 * @internal
 */
export const LibraryBookCodec: StructCodec<T.LibraryBook> = {
  dataWords: 1,
  pointerCount: 8,
  write(s, v, caps) {
    s.setText(0, v.workId ?? "");
    s.setUint16(0, ord(A.WORK_KINDS, v.kind ?? A.WORK_KINDS[0]!, "WorkKind"));
    s.setText(1, v.title ?? "");
    if (v.description !== undefined) {
      s.setText(2, v.description ?? "");
    }
    if (v.seriesPosition !== undefined) {
      s.setText(3, v.seriesPosition ?? "");
    }
    s.setTextList(4, v.genres ?? []);
    {
      const list = v.names ?? [];
      const items = s.initStructList(5, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        LibraryNameCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.editions ?? [];
      const items = s.initStructList(6, list.length, 2, 7);
      for (let i = 0; i < items.length; i++) {
        LibraryEditionCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setBool(16, v.held ?? false);
    if (v.libraryUrl !== undefined) {
      s.setText(7, v.libraryUrl ?? "");
    }
  },
  read(s, caps) {
    const out: T.LibraryBook = {
      workId: s.getText(0),
      kind: fromOrd(A.WORK_KINDS, s.getUint16(0), "WorkKind"),
      title: s.getText(1),
      genres: s.getTextList(4),
      names: s.getStructList(5, 1, 2).map((item) => LibraryNameCodec.read(item, caps)),
      editions: s.getStructList(6, 2, 7).map((item) => LibraryEditionCodec.read(item, caps)),
      held: s.getBool(16),
    };
    const descriptionValue = s.getText(2);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const seriesPositionValue = s.getText(3);
    if (!(seriesPositionValue === "")) {
      out.seriesPosition = seriesPositionValue;
    }
    const libraryUrlValue = s.getText(7);
    if (!(libraryUrlValue === "")) {
      out.libraryUrl = libraryUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `LibraryBookReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryBookReplyCodec: StructCodec<T.LibraryBookReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          LibraryBookCodec.write(s.initStruct(0, 1, 8), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("LibraryBookReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: LibraryBookCodec.read(s.getStruct(0, 1, 8), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("LibraryBookReply", disc);
    }
  },
};

/**
 * Wire codec for `NameQuery` (1 data words, 2 pointers).
 *
 * @internal
 */
export const NameQueryCodec: StructCodec<T.NameQuery> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.LIBRARY_NAME_KINDS, v.kind ?? A.LIBRARY_NAME_KINDS[0]!, "LibraryNameKind"));
    if (v.forPatron !== undefined) {
      s.setText(0, v.forPatron ?? "");
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(1, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.NameQuery = {
      kind: fromOrd(A.LIBRARY_NAME_KINDS, s.getUint16(0), "LibraryNameKind"),
    };
    const forPatronValue = s.getText(0);
    if (!(forPatronValue === "")) {
      out.forPatron = forPatronValue;
    }
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(1);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NamePage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const NamePageCodec: StructCodec<T.NamePage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.names ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        LibraryNameCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.NamePage = {
      names: s.getStructList(0, 1, 2).map((item) => LibraryNameCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `NamePageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NamePageReplyCodec: StructCodec<T.NamePageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          NamePageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("NamePageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: NamePageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("NamePageReply", disc);
    }
  },
};

/**
 * Wire codec for `DownloadQuery` (1 data words, 2 pointers).
 *
 * @internal
 */
export const DownloadQueryCodec: StructCodec<T.DownloadQuery> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.DOWNLOAD_FILTERS, v.state ?? A.DOWNLOAD_FILTERS[0]!, "DownloadFilter"));
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(1, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.DownloadQuery = {
      state: fromOrd(A.DOWNLOAD_FILTERS, s.getUint16(0), "DownloadFilter"),
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(1);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DownloadEntry` (2 data words, 3 pointers).
 *
 * @internal
 */
export const DownloadEntryCodec: StructCodec<T.DownloadEntry> = {
  dataWords: 2,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    s.setText(1, v.editionId ?? "");
    s.setText(2, v.title ?? "");
    s.setUint16(0, ord(A.DOWNLOAD_STATES, v.state ?? A.DOWNLOAD_STATES[0]!, "DownloadState"));
    s.setUint64(1, BigInt(v.changedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.DownloadEntry = {
      editionId: s.getText(1),
      title: s.getText(2),
      state: fromOrd(A.DOWNLOAD_STATES, s.getUint16(0), "DownloadState"),
      changedAtUnixMs: Number(s.getUint64(1)),
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DownloadPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const DownloadPageCodec: StructCodec<T.DownloadPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.downloads ?? [];
      const items = s.initStructList(0, list.length, 2, 3);
      for (let i = 0; i < items.length; i++) {
        DownloadEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.DownloadPage = {
      downloads: s.getStructList(0, 2, 3).map((item) => DownloadEntryCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DownloadPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DownloadPageReplyCodec: StructCodec<T.DownloadPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DownloadPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DownloadPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DownloadPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DownloadPageReply", disc);
    }
  },
};

/**
 * Wire codec for `DownloadAsk` (0 data words, 2 pointers).
 *
 * @internal
 */
export const DownloadAskCodec: StructCodec<T.DownloadAsk> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.book != null) {
      BookRefCodec.write(s.initStruct(0, 0, 6), v.book, caps);
    }
    if (v.forPatron !== undefined) {
      s.setText(1, v.forPatron ?? "");
    }
  },
  read(s, caps) {
    const out: T.DownloadAsk = {
      book: BookRefCodec.read(s.getStruct(0, 0, 6), caps),
    };
    const forPatronValue = s.getText(1);
    if (!(forPatronValue === "")) {
      out.forPatron = forPatronValue;
    }
    return out;
  },
};

/**
 * Wire codec for `DownloadAsked` (1 data words, 0 pointers).
 *
 * @internal
 */
export const DownloadAskedCodec: StructCodec<T.DownloadAsked> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint16(0, ord(A.DOWNLOAD_ASK_OUTCOMES, v.outcome ?? A.DOWNLOAD_ASK_OUTCOMES[0]!, "DownloadAskOutcome"));
  },
  read(s, caps) {
    void caps;
    return {
      outcome: fromOrd(A.DOWNLOAD_ASK_OUTCOMES, s.getUint16(0), "DownloadAskOutcome"),
    };
  },
};

/**
 * Wire codec for `DownloadAskReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DownloadAskReplyCodec: StructCodec<T.DownloadAskReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DownloadAskedCodec.write(s.initStruct(0, 1, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DownloadAskReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DownloadAskedCodec.read(s.getStruct(0, 1, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DownloadAskReply", disc);
    }
  },
};

/**
 * Wire codec for `HoldingQuery` (1 data words, 3 pointers).
 *
 * @internal
 */
export const HoldingQueryCodec: StructCodec<T.HoldingQuery> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    if (v.patronId !== undefined) {
      s.setText(1, v.patronId ?? "");
    }
    if (v.cursor !== undefined) {
      s.setText(2, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.HoldingQuery = {
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const patronIdValue = s.getText(1);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const cursorValue = s.getText(2);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `HoldingEntry` (2 data words, 4 pointers).
 *
 * @internal
 */
export const HoldingEntryCodec: StructCodec<T.HoldingEntry> = {
  dataWords: 2,
  pointerCount: 4,
  write(s, v, caps) {
    void caps;
    if (v.patronId !== undefined) {
      s.setText(0, v.patronId ?? "");
    }
    if (v.workId !== undefined) {
      s.setText(1, v.workId ?? "");
    }
    s.setText(2, v.editionId ?? "");
    s.setText(3, v.pluginKey ?? "");
    s.setBool(0, v.downloadable ?? false);
    s.setUint64(1, BigInt(v.addedAtUnixMs ?? 0));
  },
  read(s, caps) {
    void caps;
    const out: T.HoldingEntry = {
      editionId: s.getText(2),
      pluginKey: s.getText(3),
      downloadable: s.getBool(0),
      addedAtUnixMs: Number(s.getUint64(1)),
    };
    const patronIdValue = s.getText(0);
    if (!(patronIdValue === "")) {
      out.patronId = patronIdValue;
    }
    const workIdValue = s.getText(1);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    return out;
  },
};

/**
 * Wire codec for `HoldingPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const HoldingPageCodec: StructCodec<T.HoldingPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.holdings ?? [];
      const items = s.initStructList(0, list.length, 2, 4);
      for (let i = 0; i < items.length; i++) {
        HoldingEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.HoldingPage = {
      holdings: s.getStructList(0, 2, 4).map((item) => HoldingEntryCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `HoldingPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const HoldingPageReplyCodec: StructCodec<T.HoldingPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          HoldingPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("HoldingPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: HoldingPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("HoldingPageReply", disc);
    }
  },
};

/**
 * Wire codec for `FingerprintQuery` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FingerprintQueryCodec: StructCodec<T.FingerprintQuery> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.cursor !== undefined) {
      s.setText(0, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.FingerprintQuery = {
    };
    const cursorValue = s.getText(0);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `AudioFingerprint` (2 data words, 2 pointers).
 *
 * @internal
 */
export const AudioFingerprintCodec: StructCodec<T.AudioFingerprint> = {
  dataWords: 2,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.algorithm ?? "");
    s.setText(1, v.digest ?? "");
    s.setUint32(0, v.hashes ?? 0);
    s.setUint64(1, BigInt(v.durationMs ?? 0));
  },
  read(s, caps) {
    void caps;
    return {
      algorithm: s.getText(0),
      digest: s.getText(1),
      hashes: s.getUint32(0),
      durationMs: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `FingerprintedCopy` (0 data words, 6 pointers).
 *
 * @internal
 */
export const FingerprintedCopyCodec: StructCodec<T.FingerprintedCopy> = {
  dataWords: 0,
  pointerCount: 6,
  write(s, v, caps) {
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    s.setText(1, v.editionId ?? "");
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(2, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.store !== undefined) {
      s.setText(3, v.store ?? "");
    }
    {
      const list = v.files ?? [];
      const items = s.initStructList(4, list.length, 2, 2);
      for (let i = 0; i < items.length; i++) {
        AudioFingerprintCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.storeIdentifiers ?? [];
      const items = s.initStructList(5, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.FingerprintedCopy = {
      editionId: s.getText(1),
      identifiers: s.getStructList(2, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      files: s.getStructList(4, 2, 2).map((item) => AudioFingerprintCodec.read(item, caps)),
      storeIdentifiers: s.getStructList(5, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const storeValue = s.getText(3);
    if (!(storeValue === "")) {
      out.store = storeValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FingerprintPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const FingerprintPageCodec: StructCodec<T.FingerprintPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.copies ?? [];
      const items = s.initStructList(0, list.length, 0, 6);
      for (let i = 0; i < items.length; i++) {
        FingerprintedCopyCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.FingerprintPage = {
      copies: s.getStructList(0, 0, 6).map((item) => FingerprintedCopyCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FingerprintPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FingerprintPageReplyCodec: StructCodec<T.FingerprintPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          FingerprintPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FingerprintPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: FingerprintPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FingerprintPageReply", disc);
    }
  },
};

/**
 * Wire codec for `FingerprintRead` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FingerprintReadCodec: StructCodec<T.FingerprintRead> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.digest ?? "");
    s.setUint32(0, v.offset ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      digest: s.getText(0),
      offset: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `FingerprintBytes` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FingerprintBytesCodec: StructCodec<T.FingerprintBytes> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setData(0, v.bytes ?? EMPTY_BYTES);
    s.setUint32(0, v.size ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      bytes: s.getData(0),
      size: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `FingerprintBytesReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FingerprintBytesReplyCodec: StructCodec<T.FingerprintBytesReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          FingerprintBytesCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FingerprintBytesReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: FingerprintBytesCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FingerprintBytesReply", disc);
    }
  },
};

/**
 * Wire codec for `ListingQuery` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ListingQueryCodec: StructCodec<T.ListingQuery> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    if (v.cursor !== undefined) {
      s.setText(0, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ListingQuery = {
    };
    const cursorValue = s.getText(0);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `EditionListing` (2 data words, 12 pointers).
 *
 * @internal
 */
export const EditionListingCodec: StructCodec<T.EditionListing> = {
  dataWords: 2,
  pointerCount: 12,
  write(s, v, caps) {
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    s.setText(1, v.editionId ?? "");
    {
      const list = v.identifiers ?? [];
      const items = s.initStructList(2, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        IdentifierCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.sourcePackage !== undefined) {
      s.setText(3, v.sourcePackage ?? "");
    }
    s.setUint16(0, ord(A.MEDIA_KINDS, v.mediaKind ?? A.MEDIA_KINDS[0]!, "MediaKind"));
    s.setText(4, v.title ?? "");
    if (v.subtitle !== undefined) {
      s.setText(5, v.subtitle ?? "");
    }
    s.setTextList(6, v.authors ?? []);
    s.setTextList(7, v.narrators ?? []);
    {
      const list = v.series ?? [];
      const items = s.initStructList(8, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        SeriesEntryCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.publisher !== undefined) {
      s.setText(9, v.publisher ?? "");
    }
    if (v.publishedAt !== undefined) {
      s.setText(10, v.publishedAt ?? "");
    }
    if (v.lengthMinutes !== undefined) {
      s.setUint64(1, BigInt(v.lengthMinutes ?? 0));
    }
    if (v.language !== undefined) {
      s.setText(11, v.language ?? "");
    }
    s.setUint16(1, ord(A.ABRIDGEMENTS, v.abridgement ?? A.ABRIDGEMENTS[0]!, "Abridgement"));
  },
  read(s, caps) {
    const out: T.EditionListing = {
      editionId: s.getText(1),
      identifiers: s.getStructList(2, 1, 2).map((item) => IdentifierCodec.read(item, caps)),
      mediaKind: fromOrd(A.MEDIA_KINDS, s.getUint16(0), "MediaKind"),
      title: s.getText(4),
      authors: s.getTextList(6),
      narrators: s.getTextList(7),
      series: s.getStructList(8, 0, 3).map((item) => SeriesEntryCodec.read(item, caps)),
      abridgement: fromOrd(A.ABRIDGEMENTS, s.getUint16(1), "Abridgement"),
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const sourcePackageValue = s.getText(3);
    if (!(sourcePackageValue === "")) {
      out.sourcePackage = sourcePackageValue;
    }
    const subtitleValue = s.getText(5);
    if (!(subtitleValue === "")) {
      out.subtitle = subtitleValue;
    }
    const publisherValue = s.getText(9);
    if (!(publisherValue === "")) {
      out.publisher = publisherValue;
    }
    const publishedAtValue = s.getText(10);
    if (!(publishedAtValue === "")) {
      out.publishedAt = publishedAtValue;
    }
    const lengthMinutesValue = Number(s.getUint64(1));
    if (!(lengthMinutesValue === 0)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    const languageValue = s.getText(11);
    if (!(languageValue === "")) {
      out.language = languageValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ListingPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ListingPageCodec: StructCodec<T.ListingPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.listings ?? [];
      const items = s.initStructList(0, list.length, 2, 12);
      for (let i = 0; i < items.length; i++) {
        EditionListingCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.ListingPage = {
      listings: s.getStructList(0, 2, 12).map((item) => EditionListingCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `ListingPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ListingPageReplyCodec: StructCodec<T.ListingPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ListingPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ListingPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ListingPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ListingPageReply", disc);
    }
  },
};

/**
 * Wire codec for `StoreSearch` (1 data words, 3 pointers).
 *
 * @internal
 */
export const StoreSearchCodec: StructCodec<T.StoreSearch> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.query ?? "");
    if (v.forPatron !== undefined) {
      s.setText(1, v.forPatron ?? "");
    }
    if (v.cursor !== undefined) {
      s.setText(2, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.StoreSearch = {
      query: s.getText(0),
    };
    const forPatronValue = s.getText(1);
    if (!(forPatronValue === "")) {
      out.forPatron = forPatronValue;
    }
    const cursorValue = s.getText(2);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `StoreListing` (0 data words, 2 pointers).
 *
 * @internal
 */
export const StoreListingCodec: StructCodec<T.StoreListing> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.pluginKey ?? "");
    s.setText(1, v.productId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      pluginKey: s.getText(0),
      productId: s.getText(1),
    };
  },
};

/**
 * Wire codec for `StoreBook` (1 data words, 9 pointers).
 *
 * @internal
 */
export const StoreBookCodec: StructCodec<T.StoreBook> = {
  dataWords: 1,
  pointerCount: 9,
  write(s, v, caps) {
    if (v.workId !== undefined) {
      s.setText(0, v.workId ?? "");
    }
    s.setText(1, v.title ?? "");
    if (v.authors !== undefined) {
      s.setText(2, v.authors ?? "");
    }
    if (v.narrators !== undefined) {
      s.setText(3, v.narrators ?? "");
    }
    if (v.series !== undefined) {
      s.setText(4, v.series ?? "");
    }
    if (v.seriesPosition !== undefined) {
      s.setText(5, v.seriesPosition ?? "");
    }
    if (v.asin !== undefined) {
      s.setText(6, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(7, v.isbn ?? "");
    }
    if (v.lengthMinutes !== undefined) {
      s.setUint64(0, BigInt(v.lengthMinutes ?? 0));
    }
    {
      const list = v.listings ?? [];
      const items = s.initStructList(8, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        StoreListingCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.StoreBook = {
      title: s.getText(1),
      listings: s.getStructList(8, 0, 2).map((item) => StoreListingCodec.read(item, caps)),
    };
    const workIdValue = s.getText(0);
    if (!(workIdValue === "")) {
      out.workId = workIdValue;
    }
    const authorsValue = s.getText(2);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const narratorsValue = s.getText(3);
    if (!(narratorsValue === "")) {
      out.narrators = narratorsValue;
    }
    const seriesValue = s.getText(4);
    if (!(seriesValue === "")) {
      out.series = seriesValue;
    }
    const seriesPositionValue = s.getText(5);
    if (!(seriesPositionValue === "")) {
      out.seriesPosition = seriesPositionValue;
    }
    const asinValue = s.getText(6);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(7);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    const lengthMinutesValue = Number(s.getUint64(0));
    if (!(lengthMinutesValue === 0)) {
      out.lengthMinutes = lengthMinutesValue;
    }
    return out;
  },
};

/**
 * Wire codec for `StoreBookPage` (0 data words, 2 pointers).
 *
 * @internal
 */
export const StoreBookPageCodec: StructCodec<T.StoreBookPage> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.books ?? [];
      const items = s.initStructList(0, list.length, 1, 9);
      for (let i = 0; i < items.length; i++) {
        StoreBookCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.cursor !== undefined) {
      s.setText(1, v.cursor ?? "");
    }
  },
  read(s, caps) {
    const out: T.StoreBookPage = {
      books: s.getStructList(0, 1, 9).map((item) => StoreBookCodec.read(item, caps)),
    };
    const cursorValue = s.getText(1);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `StoreBookPageReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const StoreBookPageReplyCodec: StructCodec<T.StoreBookPageReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          StoreBookPageCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("StoreBookPageReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: StoreBookPageCodec.read(s.getStruct(0, 0, 2), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("StoreBookPageReply", disc);
    }
  },
};

/**
 * Wire codec for `ShelfInfo` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ShelfInfoCodec: StructCodec<T.ShelfInfo> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.shelfId ?? "");
    s.setText(1, v.title ?? "");
    s.setUint32(0, v.books ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      shelfId: s.getText(0),
      title: s.getText(1),
      books: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `ShelfList` (0 data words, 1 pointers).
 *
 * @internal
 */
export const ShelfListCodec: StructCodec<T.ShelfList> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.shelves ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        ShelfInfoCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      shelves: s.getStructList(0, 1, 2).map((item) => ShelfInfoCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `ShelfListReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ShelfListReplyCodec: StructCodec<T.ShelfListReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ShelfListCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ShelfListReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ShelfListCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ShelfListReply", disc);
    }
  },
};

/**
 * Wire codec for `ShelfQuery` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ShelfQueryCodec: StructCodec<T.ShelfQuery> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.patronId ?? "");
    s.setText(1, v.shelfId ?? "");
    if (v.cursor !== undefined) {
      s.setText(2, v.cursor ?? "");
    }
    if (v.limit !== undefined) {
      s.setUint32(0, v.limit ?? 0);
    }
  },
  read(s, caps) {
    void caps;
    const out: T.ShelfQuery = {
      patronId: s.getText(0),
      shelfId: s.getText(1),
    };
    const cursorValue = s.getText(2);
    if (!(cursorValue === "")) {
      out.cursor = cursorValue;
    }
    const limitValue = s.getUint32(0);
    if (!(limitValue === 0)) {
      out.limit = limitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MatchBook` (0 data words, 8 pointers).
 *
 * @internal
 */
export const MatchBookCodec: StructCodec<T.MatchBook> = {
  dataWords: 0,
  pointerCount: 8,
  write(s, v, caps) {
    void caps;
    if (v.asin !== undefined) {
      s.setText(0, v.asin ?? "");
    }
    if (v.isbn !== undefined) {
      s.setText(1, v.isbn ?? "");
    }
    s.setText(2, v.title ?? "");
    if (v.authors !== undefined) {
      s.setText(3, v.authors ?? "");
    }
    if (v.series !== undefined) {
      s.setText(4, v.series ?? "");
    }
    if (v.genres !== undefined) {
      s.setText(5, v.genres ?? "");
    }
    if (v.description !== undefined) {
      s.setText(6, v.description ?? "");
    }
    if (v.format !== undefined) {
      s.setText(7, v.format ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.MatchBook = {
      title: s.getText(2),
    };
    const asinValue = s.getText(0);
    if (!(asinValue === "")) {
      out.asin = asinValue;
    }
    const isbnValue = s.getText(1);
    if (!(isbnValue === "")) {
      out.isbn = isbnValue;
    }
    const authorsValue = s.getText(3);
    if (!(authorsValue === "")) {
      out.authors = authorsValue;
    }
    const seriesValue = s.getText(4);
    if (!(seriesValue === "")) {
      out.series = seriesValue;
    }
    const genresValue = s.getText(5);
    if (!(genresValue === "")) {
      out.genres = genresValue;
    }
    const descriptionValue = s.getText(6);
    if (!(descriptionValue === "")) {
      out.description = descriptionValue;
    }
    const formatValue = s.getText(7);
    if (!(formatValue === "")) {
      out.format = formatValue;
    }
    return out;
  },
};

/**
 * Wire codec for `MatchQuery` (1 data words, 2 pointers).
 *
 * @internal
 */
export const MatchQueryCodec: StructCodec<T.MatchQuery> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.patronId ?? "");
    {
      const list = v.books ?? [];
      const items = s.initStructList(1, list.length, 0, 8);
      for (let i = 0; i < items.length; i++) {
        MatchBookCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setBool(0, v.withOffers ?? false);
    if (v.radarLimit !== undefined) {
      s.setUint32(1, v.radarLimit ?? 0);
    }
  },
  read(s, caps) {
    const out: T.MatchQuery = {
      patronId: s.getText(0),
      books: s.getStructList(1, 0, 8).map((item) => MatchBookCodec.read(item, caps)),
      withOffers: s.getBool(0),
    };
    const radarLimitValue = s.getUint32(1);
    if (!(radarLimitValue === 0)) {
      out.radarLimit = radarLimitValue;
    }
    return out;
  },
};

/**
 * Wire codec for `BookOffer` (1 data words, 5 pointers).
 *
 * @internal
 */
export const BookOfferCodec: StructCodec<T.BookOffer> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.pluginKey ?? "");
    s.setUint32(0, v.priceCents ?? 0);
    s.setText(1, v.currency ?? "");
    if (v.url !== undefined) {
      s.setText(2, v.url ?? "");
    }
    if (v.audience !== undefined) {
      s.setText(3, v.audience ?? "");
    }
    if (v.credits !== undefined) {
      s.setUint32(1, v.credits ?? 0);
    }
    if (v.observedAt !== undefined) {
      s.setText(4, v.observedAt ?? "");
    }
  },
  read(s, caps) {
    void caps;
    const out: T.BookOffer = {
      pluginKey: s.getText(0),
      priceCents: s.getUint32(0),
      currency: s.getText(1),
    };
    const urlValue = s.getText(2);
    if (!(urlValue === "")) {
      out.url = urlValue;
    }
    const audienceValue = s.getText(3);
    if (!(audienceValue === "")) {
      out.audience = audienceValue;
    }
    const creditsValue = s.getUint32(1);
    if (!(creditsValue === 0)) {
      out.credits = creditsValue;
    }
    const observedAtValue = s.getText(4);
    if (!(observedAtValue === "")) {
      out.observedAt = observedAtValue;
    }
    return out;
  },
};

/**
 * Wire codec for `BookMatch` (1 data words, 5 pointers).
 *
 * @internal
 */
export const BookMatchCodec: StructCodec<T.BookMatch> = {
  dataWords: 1,
  pointerCount: 5,
  write(s, v, caps) {
    s.setBool(0, v.known ?? false);
    s.setUint32(1, v.percent ?? 0);
    s.setBool(1, v.held ?? false);
    {
      const list = v.offers ?? [];
      const items = s.initStructList(0, list.length, 1, 5);
      for (let i = 0; i < items.length; i++) {
        BookOfferCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.sampleUrl !== undefined) {
      s.setText(1, v.sampleUrl ?? "");
    }
    if (v.libraryUrl !== undefined) {
      s.setText(2, v.libraryUrl ?? "");
    }
    if (v.discoverUrl !== undefined) {
      s.setText(3, v.discoverUrl ?? "");
    }
    {
      const list = v.radar ?? [];
      const items = s.initStructList(4, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        BookRadarAxisCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    const out: T.BookMatch = {
      known: s.getBool(0),
      percent: s.getUint32(1),
      held: s.getBool(1),
      offers: s.getStructList(0, 1, 5).map((item) => BookOfferCodec.read(item, caps)),
      radar: s.getStructList(4, 1, 1).map((item) => BookRadarAxisCodec.read(item, caps)),
    };
    const sampleUrlValue = s.getText(1);
    if (!(sampleUrlValue === "")) {
      out.sampleUrl = sampleUrlValue;
    }
    const libraryUrlValue = s.getText(2);
    if (!(libraryUrlValue === "")) {
      out.libraryUrl = libraryUrlValue;
    }
    const discoverUrlValue = s.getText(3);
    if (!(discoverUrlValue === "")) {
      out.discoverUrl = discoverUrlValue;
    }
    return out;
  },
};

/**
 * Wire codec for `BookMatches` (0 data words, 1 pointers).
 *
 * @internal
 */
export const BookMatchesCodec: StructCodec<T.BookMatches> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.books ?? [];
      const items = s.initStructList(0, list.length, 1, 5);
      for (let i = 0; i < items.length; i++) {
        BookMatchCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      books: s.getStructList(0, 1, 5).map((item) => BookMatchCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `BookMatchesReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const BookMatchesReplyCodec: StructCodec<T.BookMatchesReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          BookMatchesCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("BookMatchesReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: BookMatchesCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("BookMatchesReply", disc);
    }
  },
};

/**
 * Wire codec for `BookRadarAxis` (1 data words, 1 pointers).
 *
 * @internal
 */
export const BookRadarAxisCodec: StructCodec<T.BookRadarAxis> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint32(0, v.share ?? 0);
    s.setUint32(1, v.bookShare ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      share: s.getUint32(0),
      bookShare: s.getUint32(1),
    };
  },
};

/**
 * Wire codec for `FetchedStream` (4 data words, 5 pointers).
 *
 * @internal
 */
export const FetchedStreamCodec: StructCodec<T.FetchedStream> = {
  dataWords: 4,
  pointerCount: 5,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    s.setUint16(0, ord(A.FETCHED_FILE_ROLES, v.role ?? A.FETCHED_FILE_ROLES[0]!, "FetchedFileRole"));
    if (v.contentType !== undefined) {
      s.setText(1, v.contentType ?? "");
    }
    if (v.title !== undefined) {
      s.setText(2, v.title ?? "");
    }
    if (v.durationMs !== undefined) {
      s.setUint64(1, BigInt(v.durationMs ?? 0));
    }
    if (v.size !== undefined) {
      s.setUint64(2, BigInt(v.size ?? 0));
    }
    s.setUint64(3, BigInt(v.startOffset ?? 0));
    if (v.body != null) {
      s.setCap(3, caps.exportCap(v.body));
    }
    if (v.validator !== undefined) {
      s.setText(4, v.validator ?? "");
    }
  },
  read(s, caps) {
    const out: T.FetchedStream = {
      key: s.getText(0),
      role: fromOrd(A.FETCHED_FILE_ROLES, s.getUint16(0), "FetchedFileRole"),
      startOffset: Number(s.getUint64(3)),
    };
    const contentTypeValue = s.getText(1);
    if (!(contentTypeValue === "")) {
      out.contentType = contentTypeValue;
    }
    const titleValue = s.getText(2);
    if (!(titleValue === "")) {
      out.title = titleValue;
    }
    const durationMsValue = Number(s.getUint64(1));
    if (!(durationMsValue === 0)) {
      out.durationMs = durationMsValue;
    }
    const sizeValue = Number(s.getUint64(2));
    if (!(sizeValue === 0)) {
      out.size = sizeValue;
    }
    const bodyValue = caps.importCap(s.getCapIndex(3)) as T.ByteSource;
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    const validatorValue = s.getText(4);
    if (!(validatorValue === "")) {
      out.validator = validatorValue;
    }
    return out;
  },
};

/**
 * Wire codec for `PlainFetch` (3 data words, 4 pointers).
 *
 * @internal
 */
export const PlainFetchCodec: StructCodec<T.PlainFetch> = {
  dataWords: 3,
  pointerCount: 4,
  write(s, v, caps) {
    s.setUint16(0, ord(A.MEDIA_KINDS, v.mediaKind ?? A.MEDIA_KINDS[0]!, "MediaKind"));
    {
      const list = v.files ?? [];
      const items = s.initStructList(0, list.length, 4, 5);
      for (let i = 0; i < items.length; i++) {
        FetchedStreamCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.chapters ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        ChapterMarkerCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.pdfUrl !== undefined) {
      s.setText(2, v.pdfUrl ?? "");
    }
    if (v.refreshedCredentials !== undefined) {
      s.setData(3, v.refreshedCredentials ?? EMPTY_BYTES);
    }
    s.setUint16(1, ord(A.CHAPTER_KINDS, v.chapterKind ?? A.CHAPTER_KINDS[0]!, "ChapterKind"));
    if (v.leadInCutMs !== undefined) {
      s.setUint64(1, BigInt(v.leadInCutMs ?? 0));
    }
    if (v.tailCutMs !== undefined) {
      s.setUint64(2, BigInt(v.tailCutMs ?? 0));
    }
  },
  read(s, caps) {
    const out: T.PlainFetch = {
      mediaKind: fromOrd(A.MEDIA_KINDS, s.getUint16(0), "MediaKind"),
      files: s.getStructList(0, 4, 5).map((item) => FetchedStreamCodec.read(item, caps)),
      chapters: s.getStructList(1, 1, 1).map((item) => ChapterMarkerCodec.read(item, caps)),
      chapterKind: fromOrd(A.CHAPTER_KINDS, s.getUint16(1), "ChapterKind"),
    };
    const pdfUrlValue = s.getText(2);
    if (!(pdfUrlValue === "")) {
      out.pdfUrl = pdfUrlValue;
    }
    const refreshedCredentialsValue = s.getData(3);
    if (!(refreshedCredentialsValue.length === 0)) {
      out.refreshedCredentials = refreshedCredentialsValue;
    }
    const leadInCutMsValue = Number(s.getUint64(1));
    if (!(leadInCutMsValue === 0)) {
      out.leadInCutMs = leadInCutMsValue;
    }
    const tailCutMsValue = Number(s.getUint64(2));
    if (!(tailCutMsValue === 0)) {
      out.tailCutMs = tailCutMsValue;
    }
    return out;
  },
};

/**
 * Wire codec for `FetchTitleReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const FetchTitleReplyCodec: StructCodec<T.FetchTitleReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PlainFetchCodec.write(s.initStruct(0, 3, 4), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("FetchTitleReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PlainFetchCodec.read(s.getStruct(0, 3, 4), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("FetchTitleReply", disc);
    }
  },
};

/**
 * Wire codec for `DbValue` (2 data words, 1 pointers).
 *
 * @internal
 */
export const DbValueCodec: StructCodec<T.DbValue> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "null":
        s.setUint16(1, 0);
        s.setUint16(0, ord(A.DB_TYPES, v.value ?? A.DB_TYPES[0]!, "DbType"));
        break;
      case "boolean":
        s.setUint16(1, 1);
        s.setBool(0, v.value ?? false);
        break;
      case "int64":
        s.setUint16(1, 2);
        s.setInt64(1, v.value ?? 0);
        break;
      case "float64":
        s.setUint16(1, 3);
        s.setFloat64(1, v.value ?? 0);
        break;
      case "text":
        s.setUint16(1, 4);
        s.setText(0, v.value ?? "");
        break;
      case "bytes":
        s.setUint16(1, 5);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      default:
        throw unknownUnion("DbValue", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(1);
    switch (disc) {
      case 0:
        return { kind: "null", value: fromOrd(A.DB_TYPES, s.getUint16(0), "DbType") };
      case 1:
        return { kind: "boolean", value: s.getBool(0) };
      case 2:
        return { kind: "int64", value: s.getInt64(1) };
      case 3:
        return { kind: "float64", value: s.getFloat64(1) };
      case 4:
        return { kind: "text", value: s.getText(0) };
      case 5:
        return { kind: "bytes", value: s.getData(0) };
      default:
        throw unknownUnion("DbValue", disc);
    }
  },
};

/**
 * Wire codec for `DbColumn` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbColumnCodec: StructCodec<T.DbColumn> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint16(0, ord(A.DB_TYPES, v.dbType ?? A.DB_TYPES[0]!, "DbType"));
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      dbType: fromOrd(A.DB_TYPES, s.getUint16(0), "DbType"),
    };
  },
};

/**
 * Wire codec for `DbRow` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DbRowCodec: StructCodec<T.DbRow> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.values ?? [];
      const items = s.initStructList(0, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      values: s.getStructList(0, 2, 1).map((item) => DbValueCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `DbStatement` (1 data words, 3 pointers).
 *
 * @internal
 */
export const DbStatementCodec: StructCodec<T.DbStatement> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.sql ?? "");
    {
      const list = v.parameters ?? [];
      const items = s.initStructList(1, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint16(0, ord(A.DB_STATEMENT_KINDS, v.kind ?? A.DB_STATEMENT_KINDS[0]!, "DbStatementKind"));
    s.setUint32(1, v.maxRows ?? 0);
    s.setUint16(1, ord(A.DB_RESULT_SELECTIONS, v.resultSelection ?? A.DB_RESULT_SELECTIONS[0]!, "DbResultSelection"));
    {
      const list = v.parameterSets ?? [];
      const items = s.initStructList(2, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        DbParameterSetCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      sql: s.getText(0),
      parameters: s.getStructList(1, 2, 1).map((item) => DbValueCodec.read(item, caps)),
      kind: fromOrd(A.DB_STATEMENT_KINDS, s.getUint16(0), "DbStatementKind"),
      maxRows: s.getUint32(1),
      resultSelection: fromOrd(A.DB_RESULT_SELECTIONS, s.getUint16(1), "DbResultSelection"),
      parameterSets: s.getStructList(2, 0, 1).map((item) => DbParameterSetCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `DbParameterSet` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DbParameterSetCodec: StructCodec<T.DbParameterSet> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.values ?? [];
      const items = s.initStructList(0, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      values: s.getStructList(0, 2, 1).map((item) => DbValueCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `ExecuteRequest` (1 data words, 3 pointers).
 *
 * @internal
 */
export const ExecuteRequestCodec: StructCodec<T.ExecuteRequest> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.operationId ?? "");
    s.setText(1, v.requestHash ?? "");
    {
      const list = v.statements ?? [];
      const items = s.initStructList(2, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        DbStatementCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint64(0, BigInt(v.deadlineUnixMs ?? 0));
  },
  read(s, caps) {
    return {
      operationId: s.getText(0),
      requestHash: s.getText(1),
      statements: s.getStructList(2, 1, 3).map((item) => DbStatementCodec.read(item, caps)),
      deadlineUnixMs: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `SqlSpan` (1 data words, 0 pointers).
 *
 * @internal
 */
export const SqlSpanCodec: StructCodec<T.SqlSpan> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.start ?? 0);
    s.setUint32(1, v.end ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      start: s.getUint32(0),
      end: s.getUint32(1),
    };
  },
};

/**
 * Wire codec for `TextCollateSite` (0 data words, 1 pointers).
 *
 * @internal
 */
export const TextCollateSiteCodec: StructCodec<T.TextCollateSite> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.span != null) {
      SqlSpanCodec.write(s.initStruct(0, 1, 0), v.span, caps);
    }
  },
  read(s, caps) {
    return {
      span: SqlSpanCodec.read(s.getStruct(0, 1, 0), caps),
    };
  },
};

/**
 * Wire codec for `IntegerArithSite` (1 data words, 3 pointers).
 *
 * @internal
 */
export const IntegerArithSiteCodec: StructCodec<T.IntegerArithSite> = {
  dataWords: 1,
  pointerCount: 3,
  write(s, v, caps) {
    if (v.full != null) {
      SqlSpanCodec.write(s.initStruct(0, 1, 0), v.full, caps);
    }
    if (v.lhs != null) {
      SqlSpanCodec.write(s.initStruct(1, 1, 0), v.lhs, caps);
    }
    if (v.rhs != null) {
      SqlSpanCodec.write(s.initStruct(2, 1, 0), v.rhs, caps);
    }
    s.setUint16(0, ord(A.INTEGER_ARITH_KINDS, v.kind ?? A.INTEGER_ARITH_KINDS[0]!, "IntegerArithKind"));
  },
  read(s, caps) {
    return {
      full: SqlSpanCodec.read(s.getStruct(0, 1, 0), caps),
      lhs: SqlSpanCodec.read(s.getStruct(1, 1, 0), caps),
      rhs: SqlSpanCodec.read(s.getStruct(2, 1, 0), caps),
      kind: fromOrd(A.INTEGER_ARITH_KINDS, s.getUint16(0), "IntegerArithKind"),
    };
  },
};

/**
 * Wire codec for `PhysicalAccess` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PhysicalAccessCodec: StructCodec<T.PhysicalAccess> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setText(1, v.column ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      column: s.getText(1),
    };
  },
};

/**
 * Wire codec for `ResolvedAssignment` (1 data words, 2 pointers).
 *
 * @internal
 */
export const ResolvedAssignmentCodec: StructCodec<T.ResolvedAssignment> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setText(1, v.column ?? "");
    s.setUint16(0, ord(A.RESOLVED_SQL_TYPES, v.dest ?? A.RESOLVED_SQL_TYPES[0]!, "ResolvedSqlType"));
    s.setUint16(1, ord(A.RESOLVED_SQL_TYPES, v.source ?? A.RESOLVED_SQL_TYPES[0]!, "ResolvedSqlType"));
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      column: s.getText(1),
      dest: fromOrd(A.RESOLVED_SQL_TYPES, s.getUint16(0), "ResolvedSqlType"),
      source: fromOrd(A.RESOLVED_SQL_TYPES, s.getUint16(1), "ResolvedSqlType"),
    };
  },
};

/**
 * Wire codec for `NamedSqlType` (1 data words, 1 pointers).
 *
 * @internal
 */
export const NamedSqlTypeCodec: StructCodec<T.NamedSqlType> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
    s.setUint16(0, ord(A.RESOLVED_SQL_TYPES, v.sqlType ?? A.RESOLVED_SQL_TYPES[0]!, "ResolvedSqlType"));
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
      sqlType: fromOrd(A.RESOLVED_SQL_TYPES, s.getUint16(0), "ResolvedSqlType"),
    };
  },
};

/**
 * Wire codec for `ColumnReference` (0 data words, 2 pointers).
 *
 * @internal
 */
export const ColumnReferenceCodec: StructCodec<T.ColumnReference> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.refTable ?? "");
    s.setTextList(1, v.refColumns ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      refTable: s.getText(0),
      refColumns: s.getTextList(1),
    };
  },
};

/**
 * Wire codec for `OptionalColumnReference` (1 data words, 1 pointers).
 *
 * @internal
 */
export const OptionalColumnReferenceCodec: StructCodec<T.OptionalColumnReference> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "none":
        s.setUint16(0, 0);
        break;
      case "some":
        s.setUint16(0, 1);
        if (v.value != null) {
          ColumnReferenceCodec.write(s.initStruct(0, 0, 2), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("OptionalColumnReference", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "none" };
      case 1:
        return { kind: "some", value: ColumnReferenceCodec.read(s.getStruct(0, 0, 2), caps) };
      default:
        throw unknownUnion("OptionalColumnReference", disc);
    }
  },
};

/**
 * Wire codec for `ForeignKeyConstraint` (0 data words, 3 pointers).
 *
 * @internal
 */
export const ForeignKeyConstraintCodec: StructCodec<T.ForeignKeyConstraint> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.columns ?? []);
    s.setText(1, v.refTable ?? "");
    s.setTextList(2, v.refColumns ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      columns: s.getTextList(0),
      refTable: s.getText(1),
      refColumns: s.getTextList(2),
    };
  },
};

/**
 * Wire codec for `TableConstraint` (1 data words, 1 pointers).
 *
 * @internal
 */
export const TableConstraintCodec: StructCodec<T.TableConstraint> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "primaryKey":
        s.setUint16(0, 0);
        s.setTextList(0, v.value ?? []);
        break;
      case "unique":
        s.setUint16(0, 1);
        s.setTextList(0, v.value ?? []);
        break;
      case "check":
        s.setUint16(0, 2);
        s.setText(0, v.value ?? "");
        break;
      case "foreignKey":
        s.setUint16(0, 3);
        if (v.value != null) {
          ForeignKeyConstraintCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("TableConstraint", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "primaryKey", value: s.getTextList(0) };
      case 1:
        return { kind: "unique", value: s.getTextList(0) };
      case 2:
        return { kind: "check", value: s.getText(0) };
      case 3:
        return { kind: "foreignKey", value: ForeignKeyConstraintCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("TableConstraint", disc);
    }
  },
};

/**
 * Wire codec for `CreateTableSchema` (0 data words, 10 pointers).
 *
 * @internal
 */
export const CreateTableSchemaCodec: StructCodec<T.CreateTableSchema> = {
  dataWords: 0,
  pointerCount: 10,
  write(s, v, caps) {
    s.setText(0, v.table ?? "");
    {
      const list = v.columns ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        NamedSqlTypeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setText(2, v.identityColumn ?? "");
    s.setBoolList(3, v.columnNotNull ?? []);
    s.setBoolList(4, v.columnUnique ?? []);
    s.setBoolList(5, v.columnPrimaryKey ?? []);
    s.setTextList(6, v.columnDefaults ?? []);
    s.setTextList(7, v.columnChecks ?? []);
    {
      const list = v.columnReferences ?? [];
      const items = s.initStructList(8, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        OptionalColumnReferenceCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.tableConstraints ?? [];
      const items = s.initStructList(9, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        TableConstraintCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      table: s.getText(0),
      columns: s.getStructList(1, 1, 1).map((item) => NamedSqlTypeCodec.read(item, caps)),
      identityColumn: s.getText(2),
      columnNotNull: s.getBoolList(3),
      columnUnique: s.getBoolList(4),
      columnPrimaryKey: s.getBoolList(5),
      columnDefaults: s.getTextList(6),
      columnChecks: s.getTextList(7),
      columnReferences: s.getStructList(8, 1, 1).map((item) => OptionalColumnReferenceCodec.read(item, caps)),
      tableConstraints: s.getStructList(9, 1, 1).map((item) => TableConstraintCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `SchemaCreate` (1 data words, 2 pointers).
 *
 * @internal
 */
export const SchemaCreateCodec: StructCodec<T.SchemaCreate> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.schema != null) {
      CreateTableSchemaCodec.write(s.initStruct(0, 0, 10), v.schema, caps);
    }
    s.setText(1, v.fingerprint ?? "");
    s.setBool(0, v.noop ?? false);
  },
  read(s, caps) {
    return {
      schema: CreateTableSchemaCodec.read(s.getStruct(0, 0, 10), caps),
      fingerprint: s.getText(1),
      noop: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `SchemaAction` (1 data words, 1 pointers).
 *
 * @internal
 */
export const SchemaActionCodec: StructCodec<T.SchemaAction> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "none":
        s.setUint16(0, 0);
        break;
      case "create":
        s.setUint16(0, 1);
        if (v.value != null) {
          SchemaCreateCodec.write(s.initStruct(0, 1, 2), v.value, caps);
        }
        break;
      case "drop":
        s.setUint16(0, 2);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("SchemaAction", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "none" };
      case 1:
        return { kind: "create", value: SchemaCreateCodec.read(s.getStruct(0, 1, 2), caps) };
      case 2:
        return { kind: "drop", value: s.getText(0) };
      default:
        throw unknownUnion("SchemaAction", disc);
    }
  },
};

/**
 * Wire codec for `ResolvedStatement` (0 data words, 8 pointers).
 *
 * @internal
 */
export const ResolvedStatementCodec: StructCodec<T.ResolvedStatement> = {
  dataWords: 0,
  pointerCount: 8,
  write(s, v, caps) {
    s.setText(0, v.statementHash ?? "");
    {
      const list = v.outputColumns ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        NamedSqlTypeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.physicalAccesses ?? [];
      const items = s.initStructList(2, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PhysicalAccessCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.assignments ?? [];
      const items = s.initStructList(3, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        ResolvedAssignmentCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.textCollateSites ?? [];
      const items = s.initStructList(4, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        TextCollateSiteCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.integerArithSites ?? [];
      const items = s.initStructList(5, list.length, 1, 3);
      for (let i = 0; i < items.length; i++) {
        IntegerArithSiteCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(6, v.functions ?? []);
    if (v.schemaAction != null) {
      SchemaActionCodec.write(s.initStruct(7, 1, 1), v.schemaAction, caps);
    }
  },
  read(s, caps) {
    return {
      statementHash: s.getText(0),
      outputColumns: s.getStructList(1, 1, 1).map((item) => NamedSqlTypeCodec.read(item, caps)),
      physicalAccesses: s.getStructList(2, 0, 2).map((item) => PhysicalAccessCodec.read(item, caps)),
      assignments: s.getStructList(3, 1, 2).map((item) => ResolvedAssignmentCodec.read(item, caps)),
      textCollateSites: s.getStructList(4, 0, 1).map((item) => TextCollateSiteCodec.read(item, caps)),
      integerArithSites: s.getStructList(5, 1, 3).map((item) => IntegerArithSiteCodec.read(item, caps)),
      functions: s.getTextList(6),
      schemaAction: SchemaActionCodec.read(s.getStruct(7, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for `AdapterReceipt` (1 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterReceiptCodec: StructCodec<T.AdapterReceipt> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.guestLen ?? 0);
    s.setText(0, v.guestHash ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      guestLen: s.getUint32(0),
      guestHash: s.getText(0),
    };
  },
};

/**
 * Wire codec for `AdapterStatement` (1 data words, 4 pointers).
 *
 * @internal
 */
export const AdapterStatementCodec: StructCodec<T.AdapterStatement> = {
  dataWords: 1,
  pointerCount: 4,
  write(s, v, caps) {
    s.setText(0, v.sql ?? "");
    {
      const list = v.parameters ?? [];
      const items = s.initStructList(1, list.length, 2, 1);
      for (let i = 0; i < items.length; i++) {
        DbValueCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint16(0, ord(A.DB_STATEMENT_KINDS, v.kind ?? A.DB_STATEMENT_KINDS[0]!, "DbStatementKind"));
    s.setUint32(1, v.maxRows ?? 0);
    s.setUint16(1, ord(A.DB_RESULT_SELECTIONS, v.resultSelection ?? A.DB_RESULT_SELECTIONS[0]!, "DbResultSelection"));
    if (v.proof != null) {
      ResolvedStatementCodec.write(s.initStruct(2, 0, 8), v.proof, caps);
    }
    {
      const list = v.parameterSets ?? [];
      const items = s.initStructList(3, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        DbParameterSetCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      sql: s.getText(0),
      parameters: s.getStructList(1, 2, 1).map((item) => DbValueCodec.read(item, caps)),
      kind: fromOrd(A.DB_STATEMENT_KINDS, s.getUint16(0), "DbStatementKind"),
      maxRows: s.getUint32(1),
      resultSelection: fromOrd(A.DB_RESULT_SELECTIONS, s.getUint16(1), "DbResultSelection"),
      proof: ResolvedStatementCodec.read(s.getStruct(2, 0, 8), caps),
      parameterSets: s.getStructList(3, 0, 1).map((item) => DbParameterSetCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `AdapterExecuteRequest` (2 data words, 7 pointers).
 *
 * @internal
 */
export const AdapterExecuteRequestCodec: StructCodec<T.AdapterExecuteRequest> = {
  dataWords: 2,
  pointerCount: 7,
  write(s, v, caps) {
    s.setText(0, v.operationId ?? "");
    s.setText(1, v.requestHash ?? "");
    {
      const list = v.statements ?? [];
      const items = s.initStructList(2, list.length, 1, 4);
      for (let i = 0; i < items.length; i++) {
        AdapterStatementCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint64(0, BigInt(v.deadlineUnixMs ?? 0));
    s.setUint16(4, ord(A.ISOLATION_REQS, v.isolation ?? A.ISOLATION_REQS[0]!, "IsolationReq"));
    if (v.receipt != null) {
      AdapterReceiptCodec.write(s.initStruct(3, 1, 1), v.receipt, caps);
    }
    {
      const list = v.commitNotices ?? [];
      const items = s.initStructList(4, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        DbCommitNoticeCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setTextList(5, v.locks ?? []);
    s.setUint32List(6, v.skipLockedStatements ?? []);
  },
  read(s, caps) {
    return {
      operationId: s.getText(0),
      requestHash: s.getText(1),
      statements: s.getStructList(2, 1, 4).map((item) => AdapterStatementCodec.read(item, caps)),
      deadlineUnixMs: Number(s.getUint64(0)),
      isolation: fromOrd(A.ISOLATION_REQS, s.getUint16(4), "IsolationReq"),
      receipt: AdapterReceiptCodec.read(s.getStruct(3, 1, 1), caps),
      commitNotices: s.getStructList(4, 0, 2).map((item) => DbCommitNoticeCodec.read(item, caps)),
      locks: s.getTextList(5),
      skipLockedStatements: s.getUint32List(6),
    };
  },
};

/**
 * Wire codec for `DbCommitNotice` (0 data words, 2 pointers).
 *
 * @internal
 */
export const DbCommitNoticeCodec: StructCodec<T.DbCommitNotice> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.channel ?? "");
    s.setUint32List(1, v.statements ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      channel: s.getText(0),
      statements: s.getUint32List(1),
    };
  },
};

/**
 * Wire codec for `DbSubscription` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DbSubscriptionCodec: StructCodec<T.DbSubscription> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
    };
  },
};

/**
 * Wire codec for `DbSubscriptionReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbSubscriptionReplyCodec: StructCodec<T.DbSubscriptionReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbSubscriptionCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbSubscriptionReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbSubscriptionCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbSubscriptionReply", disc);
    }
  },
};

/**
 * Wire codec for `DbNotifications` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbNotificationsCodec: StructCodec<T.DbNotifications> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.channels ?? []);
    s.setBool(0, v.resynced ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      channels: s.getTextList(0),
      resynced: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `DbNotificationsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbNotificationsReplyCodec: StructCodec<T.DbNotificationsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbNotificationsCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbNotificationsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbNotificationsCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbNotificationsReply", disc);
    }
  },
};

/**
 * Wire codec for `StatementResult` (1 data words, 2 pointers).
 *
 * @internal
 */
export const StatementResultCodec: StructCodec<T.StatementResult> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    {
      const list = v.rows ?? [];
      const items = s.initStructList(0, list.length, 0, 1);
      for (let i = 0; i < items.length; i++) {
        DbRowCodec.write(items[i]!, list[i]!, caps);
      }
    }
    {
      const list = v.columns ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        DbColumnCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint64(0, BigInt(v.rowsAffected ?? 0));
  },
  read(s, caps) {
    return {
      rows: s.getStructList(0, 0, 1).map((item) => DbRowCodec.read(item, caps)),
      columns: s.getStructList(1, 1, 1).map((item) => DbColumnCodec.read(item, caps)),
      rowsAffected: Number(s.getUint64(0)),
    };
  },
};

/**
 * Wire codec for `DbTiming` (2 data words, 1 pointers).
 *
 * @internal
 */
export const DbTimingCodec: StructCodec<T.DbTiming> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint64(0, BigInt(v.attemptElapsedUs ?? 0));
    s.setUint64(1, BigInt(v.dbExecutionUs ?? 0));
    s.setText(0, v.dbTimingSource ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      attemptElapsedUs: Number(s.getUint64(0)),
      dbExecutionUs: Number(s.getUint64(1)),
      dbTimingSource: s.getText(0),
    };
  },
};

/**
 * Wire codec for `ExecuteReply` (0 data words, 3 pointers).
 *
 * @internal
 */
export const ExecuteReplyCodec: StructCodec<T.ExecuteReply> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.operationId ?? "");
    {
      const list = v.statements ?? [];
      const items = s.initStructList(1, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        StatementResultCodec.write(items[i]!, list[i]!, caps);
      }
    }
    if (v.timing != null) {
      DbTimingCodec.write(s.initStruct(2, 2, 1), v.timing, caps);
    }
  },
  read(s, caps) {
    return {
      operationId: s.getText(0),
      statements: s.getStructList(1, 1, 2).map((item) => StatementResultCodec.read(item, caps)),
      timing: DbTimingCodec.read(s.getStruct(2, 2, 1), caps),
    };
  },
};

/**
 * Wire codec for `ExecuteResultReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ExecuteResultReplyCodec: StructCodec<T.ExecuteResultReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          ExecuteReplyCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExecuteResultReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: ExecuteReplyCodec.read(s.getStruct(0, 0, 3), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExecuteResultReply", disc);
    }
  },
};

/**
 * Wire codec for `ExecuteStreamHead` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ExecuteStreamHeadCodec: StructCodec<T.ExecuteStreamHead> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.operationId ?? "");
    s.setUint32(0, v.statementCount ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      operationId: s.getText(0),
      statementCount: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for `ExecuteStreamStatement` (2 data words, 1 pointers).
 *
 * @internal
 */
export const ExecuteStreamStatementCodec: StructCodec<T.ExecuteStreamStatement> = {
  dataWords: 2,
  pointerCount: 1,
  write(s, v, caps) {
    s.setUint32(0, v.index ?? 0);
    {
      const list = v.columns ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        DbColumnCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint64(1, BigInt(v.rowsAffected ?? 0));
  },
  read(s, caps) {
    return {
      index: s.getUint32(0),
      columns: s.getStructList(0, 1, 1).map((item) => DbColumnCodec.read(item, caps)),
      rowsAffected: Number(s.getUint64(1)),
    };
  },
};

/**
 * Wire codec for `ExecuteStreamFrame` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ExecuteStreamFrameCodec: StructCodec<T.ExecuteStreamFrame> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "head":
        s.setUint16(0, 0);
        if (v.value != null) {
          ExecuteStreamHeadCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "statement":
        s.setUint16(0, 1);
        if (v.value != null) {
          ExecuteStreamStatementCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      case "rows":
        s.setUint16(0, 2);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 0, 1);
          for (let i = 0; i < items.length; i++) {
            DbRowCodec.write(items[i]!, list[i]!, caps);
          }
        }
        break;
      case "end":
        s.setUint16(0, 3);
        if (v.value != null) {
          DbTimingCodec.write(s.initStruct(0, 2, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 4);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExecuteStreamFrame", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "head", value: ExecuteStreamHeadCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "statement", value: ExecuteStreamStatementCodec.read(s.getStruct(0, 2, 1), caps) };
      case 2:
        return { kind: "rows", value: s.getStructList(0, 0, 1).map((item) => DbRowCodec.read(item, caps)) };
      case 3:
        return { kind: "end", value: DbTimingCodec.read(s.getStruct(0, 2, 1), caps) };
      case 4:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExecuteStreamFrame", disc);
    }
  },
};

/**
 * Wire codec for `ExecuteStreamReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const ExecuteStreamReplyCodec: StructCodec<T.ExecuteStreamReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "inline":
        s.setUint16(0, 0);
        s.setData(0, v.value ?? EMPTY_BYTES);
        break;
      case "stream":
        s.setUint16(0, 1);
        if (v.value != null) {
          s.setCap(0, caps.exportCap(v.value));
        }
        break;
      case "err":
        s.setUint16(0, 2);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("ExecuteStreamReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "inline", value: s.getData(0) };
      case 1:
        return { kind: "stream", value: caps.importCap(s.getCapIndex(0)) as T.ByteSource };
      case 2:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("ExecuteStreamReply", disc);
    }
  },
};

/**
 * Wire codec for `DbCapabilities` (11 data words, 0 pointers).
 *
 * @internal
 */
export const DbCapabilitiesCodec: StructCodec<T.DbCapabilities> = {
  dataWords: 11,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.sqlContractVersion ?? 0);
    s.setBool(32, v.atomicBatch ?? false);
    s.setBool(33, v.returning ?? false);
    s.setBool(34, v.affectedRows ?? false);
    s.setBool(35, v.schemaMigrations ?? false);
    s.setBool(36, v.cancellation ?? false);
    s.setBool(37, v.timing ?? false);
    s.setUint32(2, v.maxBinds ?? 0);
    s.setUint32(3, v.maxStatements ?? 0);
    s.setUint32(4, v.maxResultRows ?? 0);
    s.setUint32(5, v.maxPayloadBytes ?? 0);
    s.setUint32(6, v.maxResultBytes ?? 0);
    s.setUint32(7, v.maxCellBytes ?? 0);
    s.setUint32(8, v.maxRequestBytes ?? 0);
    s.setUint32(9, v.maxAtomicResultBytes ?? 0);
    s.setBool(38, v.pluginDatabases ?? false);
    s.setUint32(10, v.maxFunctionArgs ?? 0);
    s.setUint32(11, v.maxSchemaColumns ?? 0);
    s.setUint32(12, v.maxPatternBytes ?? 0);
    s.setUint32(13, v.maxLoweredStatementBytes ?? 0);
    s.setBool(39, v.consistentBackupRead ?? false);
    s.setBool(40, v.atomicUnitRestore ?? false);
    s.setUint32(14, v.maxStreamedResultBytes ?? 0);
    s.setUint32(15, v.maxStreamedResultRows ?? 0);
    s.setBool(41, v.nativeSubscriptions ?? false);
    s.setUint32(16, v.maxSessionHandles ?? 0);
    s.setUint32(17, v.maxTransactionMillis ?? 0);
    s.setUint32(18, v.maxSnapshotMillis ?? 0);
    s.setUint32(19, v.maxAdapterHandles ?? 0);
    s.setUint32(20, v.maxParameterSets ?? 0);
    s.setBool(42, v.bulkInsert ?? false);
    s.setBool(43, v.nativeTransactionLocks ?? false);
    s.setBool(44, v.skipLockedClaims ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      sqlContractVersion: s.getUint32(0),
      atomicBatch: s.getBool(32),
      returning: s.getBool(33),
      affectedRows: s.getBool(34),
      schemaMigrations: s.getBool(35),
      cancellation: s.getBool(36),
      timing: s.getBool(37),
      maxBinds: s.getUint32(2),
      maxStatements: s.getUint32(3),
      maxResultRows: s.getUint32(4),
      maxPayloadBytes: s.getUint32(5),
      maxResultBytes: s.getUint32(6),
      maxCellBytes: s.getUint32(7),
      maxRequestBytes: s.getUint32(8),
      maxAtomicResultBytes: s.getUint32(9),
      pluginDatabases: s.getBool(38),
      maxFunctionArgs: s.getUint32(10),
      maxSchemaColumns: s.getUint32(11),
      maxPatternBytes: s.getUint32(12),
      maxLoweredStatementBytes: s.getUint32(13),
      consistentBackupRead: s.getBool(39),
      atomicUnitRestore: s.getBool(40),
      maxStreamedResultBytes: s.getUint32(14),
      maxStreamedResultRows: s.getUint32(15),
      nativeSubscriptions: s.getBool(41),
      maxSessionHandles: s.getUint32(16),
      maxTransactionMillis: s.getUint32(17),
      maxSnapshotMillis: s.getUint32(18),
      maxAdapterHandles: s.getUint32(19),
      maxParameterSets: s.getUint32(20),
      bulkInsert: s.getBool(42),
      nativeTransactionLocks: s.getBool(43),
      skipLockedClaims: s.getBool(44),
    };
  },
};

/**
 * Wire codec for `DbBootstrapReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbBootstrapReplyCodec: StructCodec<T.DbBootstrapReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbBootstrapCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbBootstrapReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbBootstrapCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbBootstrapReply", disc);
    }
  },
};

/**
 * Wire codec for `DbBootstrap` (0 data words, 1 pointers).
 *
 * @internal
 */
export const DbBootstrapCodec: StructCodec<T.DbBootstrap> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.engine ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      engine: s.getText(0),
    };
  },
};

/**
 * Wire codec for `DbCapabilitiesReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbCapabilitiesReplyCodec: StructCodec<T.DbCapabilitiesReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbCapabilitiesCodec.write(s.initStruct(0, 11, 0), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbCapabilitiesReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbCapabilitiesCodec.read(s.getStruct(0, 11, 0), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbCapabilitiesReply", disc);
    }
  },
};

/**
 * Wire codec for `IdentityHighWater` (1 data words, 1 pointers).
 *
 * @internal
 */
export const IdentityHighWaterCodec: StructCodec<T.IdentityHighWater> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.table ?? "");
    s.setInt64(0, v.last ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      table: s.getText(0),
      last: s.getInt64(0),
    };
  },
};

/**
 * Wire codec for `IdentityExportReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const IdentityExportReplyCodec: StructCodec<T.IdentityExportReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        {
          const list = v.value ?? [];
          const items = s.initStructList(0, list.length, 1, 1);
          for (let i = 0; i < items.length; i++) {
            IdentityHighWaterCodec.write(items[i]!, list[i]!, caps);
          }
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("IdentityExportReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: s.getStructList(0, 1, 1).map((item) => IdentityHighWaterCodec.read(item, caps)) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("IdentityExportReply", disc);
    }
  },
};

/**
 * Wire codec for `DbUnitHandle` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbUnitHandleCodec: StructCodec<T.DbUnitHandle> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.id ?? "");
    s.setBool(0, v.replacesInPlace ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      id: s.getText(0),
      replacesInPlace: s.getBool(0),
    };
  },
};

/**
 * Wire codec for `DbUnitHandleReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const DbUnitHandleReplyCodec: StructCodec<T.DbUnitHandleReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          DbUnitHandleCodec.write(s.initStruct(0, 1, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("DbUnitHandleReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: DbUnitHandleCodec.read(s.getStruct(0, 1, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("DbUnitHandleReply", disc);
    }
  },
};

/**
 * Wire codec for `StagedUnitCommit` (0 data words, 1 pointers).
 *
 * @internal
 */
export const StagedUnitCommitCodec: StructCodec<T.StagedUnitCommit> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.unitRef ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      unitRef: s.getText(0),
    };
  },
};

/**
 * Wire codec for `StagedUnitCommitReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const StagedUnitCommitReplyCodec: StructCodec<T.StagedUnitCommitReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          StagedUnitCommitCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("StagedUnitCommitReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: StagedUnitCommitCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("StagedUnitCommitReply", disc);
    }
  },
};

/**
 * Wire codec for `UserRelationsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const UserRelationsReplyCodec: StructCodec<T.UserRelationsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        s.setTextList(0, v.value ?? []);
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("UserRelationsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: s.getTextList(0) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("UserRelationsReply", disc);
    }
  },
};

/**
 * Wire codec for `PluginMigrationOp` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PluginMigrationOpCodec: StructCodec<T.PluginMigrationOp> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    switch (v.kind) {
      case "schema":
        s.setUint16(0, 0);
        s.setText(0, v.value ?? "");
        break;
      case "data":
        s.setUint16(0, 1);
        s.setText(0, v.value ?? "");
        break;
      default:
        throw unknownUnion("PluginMigrationOp", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    void caps;
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "schema", value: s.getText(0) };
      case 1:
        return { kind: "data", value: s.getText(0) };
      default:
        throw unknownUnion("PluginMigrationOp", disc);
    }
  },
};

/**
 * Wire codec for `PluginMigration` (0 data words, 2 pointers).
 *
 * @internal
 */
export const PluginMigrationCodec: StructCodec<T.PluginMigration> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.id ?? "");
    {
      const list = v.operations ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        PluginMigrationOpCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      id: s.getText(0),
      operations: s.getStructList(1, 1, 1).map((item) => PluginMigrationOpCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `PluginMigrationsOk` (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginMigrationsOkCodec: StructCodec<T.PluginMigrationsOk> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.migrations ?? [];
      const items = s.initStructList(0, list.length, 0, 2);
      for (let i = 0; i < items.length; i++) {
        PluginMigrationCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      migrations: s.getStructList(0, 0, 2).map((item) => PluginMigrationCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for `PluginMigrationsReply` (1 data words, 1 pointers).
 *
 * @internal
 */
export const PluginMigrationsReplyCodec: StructCodec<T.PluginMigrationsReply> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    switch (v.kind) {
      case "ok":
        s.setUint16(0, 0);
        if (v.value != null) {
          PluginMigrationsOkCodec.write(s.initStruct(0, 0, 1), v.value, caps);
        }
        break;
      case "err":
        s.setUint16(0, 1);
        if (v.value != null) {
          PluginErrorCodec.write(s.initStruct(0, 0, 3), v.value, caps);
        }
        break;
      default:
        throw unknownUnion("PluginMigrationsReply", (v as { kind: string }).kind);
    }
  },
  read(s, caps) {
    const disc = s.getUint16(0);
    switch (disc) {
      case 0:
        return { kind: "ok", value: PluginMigrationsOkCodec.read(s.getStruct(0, 0, 1), caps) };
      case 1:
        return { kind: "err", value: PluginErrorCodec.read(s.getStruct(0, 0, 3), caps) };
      default:
        throw unknownUnion("PluginMigrationsReply", disc);
    }
  },
};

/**
 * Wire codec for the `ByteSource.pull` params envelope (1 data words, 0 pointers).
 *
 * @internal
 */
export const ByteSourcePullParamsCodec: StructCodec<ByteSourcePullParams> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.maxBytes ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      maxBytes: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for the `ByteSource.pull` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ByteSourcePullResultsCodec: StructCodec<ByteSourcePullResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PullReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PullReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.head` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationHeadParamsCodec: StructCodec<DestinationHeadParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Destination.head` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationHeadResultsCodec: StructCodec<DestinationHeadResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HeadReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HeadReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.list` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationListParamsCodec: StructCodec<DestinationListParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.options != null) {
      ListOptionsCodec.write(s.initStruct(0, 2, 2), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      options: ListOptionsCodec.read(s.getStruct(0, 2, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.list` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationListResultsCodec: StructCodec<DestinationListResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.get` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const DestinationGetParamsCodec: StructCodec<DestinationGetParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    if (v.options != null) {
      ReadOptionsCodec.write(s.initStruct(1, 0, 1), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      options: ReadOptionsCodec.read(s.getStruct(1, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.get` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationGetResultsCodec: StructCodec<DestinationGetResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      GetReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: GetReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.put` params envelope (0 data words, 3 pointers).
 *
 * @internal
 */
export const DestinationPutParamsCodec: StructCodec<DestinationPutParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    if (v.body != null) {
      s.setCap(1, caps.exportCap(v.body));
    }
    if (v.options != null) {
      WriteOptionsCodec.write(s.initStruct(2, 2, 4), v.options, caps);
    }
  },
  read(s, caps) {
    const out: DestinationPutParams = {
      key: s.getText(0),
      options: WriteOptionsCodec.read(s.getStruct(2, 2, 4), caps),
    };
    const bodyValue = caps.importCap(s.getCapIndex(1)) as T.ByteSource;
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    return out;
  },
};

/**
 * Wire codec for the `Destination.put` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationPutResultsCodec: StructCodec<DestinationPutResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PutReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PutReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.copy` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const DestinationCopyParamsCodec: StructCodec<DestinationCopyParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.from ?? "");
    s.setText(1, v.to ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      from: s.getText(0),
      to: s.getText(1),
    };
  },
};

/**
 * Wire codec for the `Destination.copy` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationCopyResultsCodec: StructCodec<DestinationCopyResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CopyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CopyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.delete` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationDeleteParamsCodec: StructCodec<DestinationDeleteParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Destination.delete` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationDeleteResultsCodec: StructCodec<DestinationDeleteResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.commit` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const DestinationCommitParamsCodec: StructCodec<DestinationCommitParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.commitToken ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      commitToken: s.getText(1),
    };
  },
};

/**
 * Wire codec for the `Destination.commit` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationCommitResultsCodec: StructCodec<DestinationCommitResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PutReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PutReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.abortStage` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const DestinationAbortStageParamsCodec: StructCodec<DestinationAbortStageParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.commitToken ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      commitToken: s.getText(1),
    };
  },
};

/**
 * Wire codec for the `Destination.abortStage` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationAbortStageResultsCodec: StructCodec<DestinationAbortStageResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.move` params envelope (0 data words, 3 pointers).
 *
 * @internal
 */
export const DestinationMoveParamsCodec: StructCodec<DestinationMoveParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.from ?? "");
    s.setText(1, v.to ?? "");
    if (v.options != null) {
      MoveOptionsCodec.write(s.initStruct(2, 1, 1), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      from: s.getText(0),
      to: s.getText(1),
      options: MoveOptionsCodec.read(s.getStruct(2, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.move` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationMoveResultsCodec: StructCodec<DestinationMoveResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MoveReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MoveReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.moveMany` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationMoveManyParamsCodec: StructCodec<DestinationMoveManyParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      MoveManyRequestCodec.write(s.initStruct(0, 1, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: MoveManyRequestCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.moveMany` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationMoveManyResultsCodec: StructCodec<DestinationMoveManyResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MoveManyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MoveManyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.deleteMany` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationDeleteManyParamsCodec: StructCodec<DestinationDeleteManyParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for the `Destination.deleteMany` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationDeleteManyResultsCodec: StructCodec<DestinationDeleteManyResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DeleteManyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DeleteManyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.headMany` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationHeadManyParamsCodec: StructCodec<DestinationHeadManyParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for the `Destination.headMany` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationHeadManyResultsCodec: StructCodec<DestinationHeadManyResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HeadManyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HeadManyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.changes` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationChangesParamsCodec: StructCodec<DestinationChangesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ChangesRequestCodec.write(s.initStruct(0, 1, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ChangesRequestCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.changes` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationChangesResultsCodec: StructCodec<DestinationChangesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ChangesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ChangesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.translateKeys` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationTranslateKeysParamsCodec: StructCodec<DestinationTranslateKeysParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.keys ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      keys: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for the `Destination.translateKeys` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationTranslateKeysResultsCodec: StructCodec<DestinationTranslateKeysResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      TranslateKeysReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: TranslateKeysReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Destination.deleteIfMatch` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const DestinationDeleteIfMatchParamsCodec: StructCodec<DestinationDeleteIfMatchParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
    s.setText(1, v.etag ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
      etag: s.getText(1),
    };
  },
};

/**
 * Wire codec for the `Destination.deleteIfMatch` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DestinationDeleteIfMatchResultsCodec: StructCodec<DestinationDeleteIfMatchResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Source.open` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SourceOpenParamsCodec: StructCodec<SourceOpenParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Source.open` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SourceOpenResultsCodec: StructCodec<SourceOpenResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      OpenReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: OpenReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ProgressSink.report` params envelope (1 data words, 1 pointers).
 *
 * @internal
 */
export const ProgressSinkReportParamsCodec: StructCodec<ProgressSinkReportParams> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setFloat32(0, v.percent ?? 0);
    s.setText(0, v.message ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      percent: s.getFloat32(0),
      message: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `ProgressSink.report` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ProgressSinkReportResultsCodec: StructCodec<ProgressSinkReportResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Cancellation.poll` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const CancellationPollParamsCodec: StructCodec<CancellationPollParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Cancellation.poll` results envelope (1 data words, 0 pointers).
 *
 * @internal
 */
export const CancellationPollResultsCodec: StructCodec<CancellationPollResults> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setBool(0, v.cancelled ?? false);
  },
  read(s, caps) {
    void caps;
    return {
      cancelled: s.getBool(0),
    };
  },
};

/**
 * Wire codec for the `JobRunner.job` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const JobRunnerJobParamsCodec: StructCodec<JobRunnerJobParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.controller != null) {
      JobControllerCodec.write(s.initStruct(0, 0, 5), v.controller, caps);
    }
  },
  read(s, caps) {
    return {
      controller: JobControllerCodec.read(s.getStruct(0, 0, 5), caps),
    };
  },
};

/**
 * Wire codec for the `JobRunner.job` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const JobRunnerJobResultsCodec: StructCodec<JobRunnerJobResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HandleReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `EventConsumer.event` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventConsumerEventParamsCodec: StructCodec<EventConsumerEventParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      EventBatchCodec.write(s.initStruct(0, 0, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: EventBatchCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `EventConsumer.event` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventConsumerEventResultsCodec: StructCodec<EventConsumerEventResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EventBatchReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EventBatchReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `EventPublisher.publish` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventPublisherPublishParamsCodec: StructCodec<EventPublisherPublishParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      PluginEventCodec.write(s.initStruct(0, 2, 5), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: PluginEventCodec.read(s.getStruct(0, 2, 5), caps),
    };
  },
};

/**
 * Wire codec for the `EventPublisher.publish` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventPublisherPublishResultsCodec: StructCodec<EventPublisherPublishResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PublishReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PublishReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `EventPublisher.read` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventPublisherReadParamsCodec: StructCodec<EventPublisherReadParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      EventReadRequestCodec.write(s.initStruct(0, 2, 2), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: EventReadRequestCodec.read(s.getStruct(0, 2, 2), caps),
    };
  },
};

/**
 * Wire codec for the `EventPublisher.read` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const EventPublisherReadResultsCodec: StructCodec<EventPublisherReadResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EventReadReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EventReadReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ScheduledHandler.scheduled` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const ScheduledHandlerScheduledParamsCodec: StructCodec<ScheduledHandlerScheduledParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.controller != null) {
      ScheduledControllerCodec.write(s.initStruct(0, 3, 2), v.controller, caps);
    }
    if (v.cancel != null) {
      s.setCap(1, caps.exportCap(v.cancel));
    }
  },
  read(s, caps) {
    const out: ScheduledHandlerScheduledParams = {
      controller: ScheduledControllerCodec.read(s.getStruct(0, 3, 2), caps),
    };
    const cancelValue = caps.importCap(s.getCapIndex(1)) as T.Cancellation;
    if (!(cancelValue == null)) {
      out.cancel = cancelValue;
    }
    return out;
  },
};

/**
 * Wire codec for the `ScheduledHandler.scheduled` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ScheduledHandlerScheduledResultsCodec: StructCodec<ScheduledHandlerScheduledResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `QueueConsumer.queue` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueConsumerQueueParamsCodec: StructCodec<QueueConsumerQueueParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      QueueBatchCodec.write(s.initStruct(0, 0, 2), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: QueueBatchCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `QueueConsumer.queue` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueConsumerQueueResultsCodec: StructCodec<QueueConsumerQueueResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      QueueBatchReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: QueueBatchReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `QueueProducer.send` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueProducerSendParamsCodec: StructCodec<QueueProducerSendParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.message != null) {
      QueueSendMessageCodec.write(s.initStruct(0, 1, 2), v.message, caps);
    }
  },
  read(s, caps) {
    return {
      message: QueueSendMessageCodec.read(s.getStruct(0, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for the `QueueProducer.send` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueProducerSendResultsCodec: StructCodec<QueueProducerSendResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      QueueSendReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: QueueSendReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `QueueProducer.sendBatch` params envelope (1 data words, 1 pointers).
 *
 * @internal
 */
export const QueueProducerSendBatchParamsCodec: StructCodec<QueueProducerSendBatchParams> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.messages ?? [];
      const items = s.initStructList(0, list.length, 1, 2);
      for (let i = 0; i < items.length; i++) {
        QueueSendMessageCodec.write(items[i]!, list[i]!, caps);
      }
    }
    s.setUint32(0, v.delaySeconds ?? 0);
  },
  read(s, caps) {
    return {
      messages: s.getStructList(0, 1, 2).map((item) => QueueSendMessageCodec.read(item, caps)),
      delaySeconds: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for the `QueueProducer.sendBatch` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const QueueProducerSendBatchResultsCodec: StructCodec<QueueProducerSendBatchResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      QueueSendReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: QueueSendReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.get` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespaceGetParamsCodec: StructCodec<KvNamespaceGetParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.get` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespaceGetResultsCodec: StructCodec<KvNamespaceGetResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      KvGetReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: KvGetReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.put` params envelope (0 data words, 3 pointers).
 *
 * @internal
 */
export const KvNamespacePutParamsCodec: StructCodec<KvNamespacePutParams> = {
  dataWords: 0,
  pointerCount: 3,
  write(s, v, caps) {
    s.setText(0, v.key ?? "");
    s.setData(1, v.value ?? EMPTY_BYTES);
    if (v.options != null) {
      KvPutOptionsCodec.write(s.initStruct(2, 2, 1), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      key: s.getText(0),
      value: s.getData(1),
      options: KvPutOptionsCodec.read(s.getStruct(2, 2, 1), caps),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.put` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespacePutResultsCodec: StructCodec<KvNamespacePutResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      KvPutReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: KvPutReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.delete` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespaceDeleteParamsCodec: StructCodec<KvNamespaceDeleteParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.key ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      key: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.delete` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespaceDeleteResultsCodec: StructCodec<KvNamespaceDeleteResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      KvDeleteReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: KvDeleteReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.list` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespaceListParamsCodec: StructCodec<KvNamespaceListParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.options != null) {
      KvListOptionsCodec.write(s.initStruct(0, 1, 2), v.options, caps);
    }
  },
  read(s, caps) {
    return {
      options: KvListOptionsCodec.read(s.getStruct(0, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for the `KvNamespace.list` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const KvNamespaceListResultsCodec: StructCodec<KvNamespaceListResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      KvListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: KvListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetricsDataset.writeDataPoints` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetricsDatasetWriteDataPointsParamsCodec: StructCodec<MetricsDatasetWriteDataPointsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.points ?? [];
      const items = s.initStructList(0, list.length, 0, 3);
      for (let i = 0; i < items.length; i++) {
        DataPointCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      points: s.getStructList(0, 0, 3).map((item) => DataPointCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for the `MetricsDataset.writeDataPoints` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetricsDatasetWriteDataPointsResultsCodec: StructCodec<MetricsDatasetWriteDataPointsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WriteDataPointsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WriteDataPointsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.connect` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsConnectParamsCodec: StructCodec<SocketsConnectParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      SocketConnectRequestCodec.write(s.initStruct(0, 0, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: SocketConnectRequestCodec.read(s.getStruct(0, 0, 7), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.connect` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsConnectResultsCodec: StructCodec<SocketsConnectResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SocketConnectReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SocketConnectReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.send` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const SocketsSendParamsCodec: StructCodec<SocketsSendParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.socket ?? "");
    if (v.frame != null) {
      SocketFrameCodec.write(s.initStruct(1, 1, 1), v.frame, caps);
    }
  },
  read(s, caps) {
    return {
      socket: s.getText(0),
      frame: SocketFrameCodec.read(s.getStruct(1, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.send` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsSendResultsCodec: StructCodec<SocketsSendResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.close` params envelope (1 data words, 2 pointers).
 *
 * @internal
 */
export const SocketsCloseParamsCodec: StructCodec<SocketsCloseParams> = {
  dataWords: 1,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.socket ?? "");
    s.setUint16(0, v.code ?? 0);
    s.setText(1, v.reason ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      socket: s.getText(0),
      code: s.getUint16(0),
      reason: s.getText(1),
    };
  },
};

/**
 * Wire codec for the `Sockets.close` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsCloseResultsCodec: StructCodec<SocketsCloseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.setAttachment` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const SocketsSetAttachmentParamsCodec: StructCodec<SocketsSetAttachmentParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.socket ?? "");
    s.setData(1, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    void caps;
    return {
      socket: s.getText(0),
      attachment: s.getData(1),
    };
  },
};

/**
 * Wire codec for the `Sockets.setAttachment` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsSetAttachmentResultsCodec: StructCodec<SocketsSetAttachmentResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.list` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const SocketsListParamsCodec: StructCodec<SocketsListParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Sockets.list` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsListResultsCodec: StructCodec<SocketsListResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SocketListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SocketListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.setHeartbeat` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const SocketsSetHeartbeatParamsCodec: StructCodec<SocketsSetHeartbeatParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.socket ?? "");
    if (v.heartbeat != null) {
      SocketHeartbeatCodec.write(s.initStruct(1, 1, 3), v.heartbeat, caps);
    }
  },
  read(s, caps) {
    return {
      socket: s.getText(0),
      heartbeat: SocketHeartbeatCodec.read(s.getStruct(1, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Sockets.setHeartbeat` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketsSetHeartbeatResultsCodec: StructCodec<SocketsSetHeartbeatResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `SocketHandler.message` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketHandlerMessageParamsCodec: StructCodec<SocketHandlerMessageParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      SocketMessageCodec.write(s.initStruct(0, 0, 3), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: SocketMessageCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `SocketHandler.message` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketHandlerMessageResultsCodec: StructCodec<SocketHandlerMessageResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SocketMessageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SocketMessageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `SocketHandler.closed` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketHandlerClosedParamsCodec: StructCodec<SocketHandlerClosedParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      SocketClosedCodec.write(s.initStruct(0, 1, 3), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: SocketClosedCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `SocketHandler.closed` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const SocketHandlerClosedResultsCodec: StructCodec<SocketHandlerClosedResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Origin.fetch` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const OriginFetchParamsCodec: StructCodec<OriginFetchParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.request != null) {
      OriginRequestCodec.write(s.initStruct(0, 0, 4), v.request, caps);
    }
    if (v.body != null) {
      s.setCap(1, caps.exportCap(v.body));
    }
  },
  read(s, caps) {
    const out: OriginFetchParams = {
      request: OriginRequestCodec.read(s.getStruct(0, 0, 4), caps),
    };
    const bodyValue = caps.importCap(s.getCapIndex(1)) as T.ByteSource;
    if (!(bodyValue == null)) {
      out.body = bodyValue;
    }
    return out;
  },
};

/**
 * Wire codec for the `Origin.fetch` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const OriginFetchResultsCodec: StructCodec<OriginFetchResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      OriginFetchReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: OriginFetchReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Origin.connect` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const OriginConnectParamsCodec: StructCodec<OriginConnectParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.request != null) {
      OriginRequestCodec.write(s.initStruct(0, 0, 4), v.request, caps);
    }
    s.setData(1, v.attachment ?? EMPTY_BYTES);
  },
  read(s, caps) {
    return {
      request: OriginRequestCodec.read(s.getStruct(0, 0, 4), caps),
      attachment: s.getData(1),
    };
  },
};

/**
 * Wire codec for the `Origin.connect` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const OriginConnectResultsCodec: StructCodec<OriginConnectResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      OriginConnectReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: OriginConnectReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Ingress.start` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const IngressStartParamsCodec: StructCodec<IngressStartParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Ingress.start` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const IngressStartResultsCodec: StructCodec<IngressStartResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IngressStartReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IngressStartReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Ingress.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const IngressHealthParamsCodec: StructCodec<IngressHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Ingress.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const IngressHealthResultsCodec: StructCodec<IngressHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IngressHealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IngressHealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Ingress.stop` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const IngressStopParamsCodec: StructCodec<IngressStopParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Ingress.stop` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const IngressStopResultsCodec: StructCodec<IngressStopResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Provisioning.provision` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ProvisioningProvisionParamsCodec: StructCodec<ProvisioningProvisionParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ProvisionRequestCodec.write(s.initStruct(0, 0, 2), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ProvisionRequestCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Provisioning.provision` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ProvisioningProvisionResultsCodec: StructCodec<ProvisioningProvisionResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ProvisionReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ProvisionReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Provisioning.deprovision` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ProvisioningDeprovisionParamsCodec: StructCodec<ProvisioningDeprovisionParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      DeprovisionRequestCodec.write(s.initStruct(0, 0, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: DeprovisionRequestCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Provisioning.deprovision` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ProvisioningDeprovisionResultsCodec: StructCodec<ProvisioningDeprovisionResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationHealthParamsCodec: StructCodec<ObservabilityDestinationHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `ObservabilityDestination.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationHealthResultsCodec: StructCodec<ObservabilityDestinationHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.logs` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationLogsParamsCodec: StructCodec<ObservabilityDestinationLogsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.logs` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationLogsResultsCodec: StructCodec<ObservabilityDestinationLogsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.traces` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationTracesParamsCodec: StructCodec<ObservabilityDestinationTracesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.traces` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationTracesResultsCodec: StructCodec<ObservabilityDestinationTracesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.metrics` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationMetricsParamsCodec: StructCodec<ObservabilityDestinationMetricsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.metrics` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationMetricsResultsCodec: StructCodec<ObservabilityDestinationMetricsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.query` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationQueryParamsCodec: StructCodec<ObservabilityDestinationQueryParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ObservabilityQueryCodec.write(s.initStruct(0, 3, 4), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ObservabilityQueryCodec.read(s.getStruct(0, 3, 4), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.query` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationQueryResultsCodec: StructCodec<ObservabilityDestinationQueryResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityQueryReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityQueryReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.hotRows` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationHotRowsParamsCodec: StructCodec<ObservabilityDestinationHotRowsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ObservabilityHotRequestCodec.write(s.initStruct(0, 3, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ObservabilityHotRequestCodec.read(s.getStruct(0, 3, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.hotRows` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationHotRowsResultsCodec: StructCodec<ObservabilityDestinationHotRowsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityHotReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityHotReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.dataPoints` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationDataPointsParamsCodec: StructCodec<ObservabilityDestinationDataPointsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.dataPoints` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationDataPointsResultsCodec: StructCodec<ObservabilityDestinationDataPointsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.tail` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationTailParamsCodec: StructCodec<ObservabilityDestinationTailParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.batch != null) {
      ObservabilityBatchCodec.write(s.initStruct(0, 5, 1), v.batch, caps);
    }
  },
  read(s, caps) {
    return {
      batch: ObservabilityBatchCodec.read(s.getStruct(0, 5, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ObservabilityDestination.tail` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ObservabilityDestinationTailResultsCodec: StructCodec<ObservabilityDestinationTailResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ObservabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ObservabilityReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Webhooks.url` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhooksUrlParamsCodec: StructCodec<WebhooksUrlParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.name ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      name: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Webhooks.url` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhooksUrlResultsCodec: StructCodec<WebhooksUrlResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WebhookUrlReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WebhookUrlReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Webhooks.pull` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhooksPullParamsCodec: StructCodec<WebhooksPullParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      WebhookPullRequestCodec.write(s.initStruct(0, 1, 1), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: WebhookPullRequestCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Webhooks.pull` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhooksPullResultsCodec: StructCodec<WebhooksPullResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WebhookPullReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WebhookPullReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Webhooks.ack` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhooksAckParamsCodec: StructCodec<WebhooksAckParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      WebhookAckRequestCodec.write(s.initStruct(0, 0, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: WebhookAckRequestCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Webhooks.ack` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhooksAckResultsCodec: StructCodec<WebhooksAckResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `WebhookHandler.delivered` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookHandlerDeliveredParamsCodec: StructCodec<WebhookHandlerDeliveredParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.event != null) {
      WebhookDeliveredCodec.write(s.initStruct(0, 1, 1), v.event, caps);
    }
  },
  read(s, caps) {
    return {
      event: WebhookDeliveredCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `WebhookHandler.delivered` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookHandlerDeliveredResultsCodec: StructCodec<WebhookHandlerDeliveredResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `WebhookHandler.respond` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookHandlerRespondParamsCodec: StructCodec<WebhookHandlerRespondParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      WebhookRequestCodec.write(s.initStruct(0, 2, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: WebhookRequestCodec.read(s.getStruct(0, 2, 3), caps),
    };
  },
};

/**
 * Wire codec for the `WebhookHandler.respond` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const WebhookHandlerRespondResultsCodec: StructCodec<WebhookHandlerRespondResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WebhookRespondReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WebhookRespondReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.login` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginParamsCodec: StructCodec<ContentSourceLoginParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      LoginParamsCodec.write(s.initStruct(0, 2, 11), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: LoginParamsCodec.read(s.getStruct(0, 2, 11), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.login` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginResultsCodec: StructCodec<ContentSourceLoginResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LoginReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LoginReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.scan` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceScanParamsCodec: StructCodec<ContentSourceScanParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ScanParamsCodec.write(s.initStruct(0, 1, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ScanParamsCodec.read(s.getStruct(0, 1, 5), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.scan` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceScanResultsCodec: StructCodec<ContentSourceScanResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ScanReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ScanReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.fetchTitle` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceFetchTitleParamsCodec: StructCodec<ContentSourceFetchTitleParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      FetchTitleParamsCodec.write(s.initStruct(0, 1, 8), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: FetchTitleParamsCodec.read(s.getStruct(0, 1, 8), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.fetchTitle` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceFetchTitleResultsCodec: StructCodec<ContentSourceFetchTitleResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FetchTitleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FetchTitleReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listAccounts` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const ContentSourceListAccountsParamsCodec: StructCodec<ContentSourceListAccountsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `ContentSource.listAccounts` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListAccountsResultsCodec: StructCodec<ContentSourceListAccountsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SourceAccountsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SourceAccountsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.loginStart` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginStartParamsCodec: StructCodec<ContentSourceLoginStartParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      LoginParamsCodec.write(s.initStruct(0, 2, 11), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: LoginParamsCodec.read(s.getStruct(0, 2, 11), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.loginStart` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginStartResultsCodec: StructCodec<ContentSourceLoginStartResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LoginStartReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LoginStartReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.loginComplete` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginCompleteParamsCodec: StructCodec<ContentSourceLoginCompleteParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      LoginCompleteParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: LoginCompleteParamsCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.loginComplete` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginCompleteResultsCodec: StructCodec<ContentSourceLoginCompleteResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LoginReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LoginReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.searchCatalog` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceSearchCatalogParamsCodec: StructCodec<ContentSourceSearchCatalogParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      SearchCatalogParamsCodec.write(s.initStruct(0, 2, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: SearchCatalogParamsCodec.read(s.getStruct(0, 2, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.searchCatalog` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceSearchCatalogResultsCodec: StructCodec<ContentSourceSearchCatalogResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogHitsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogHitsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.expandCandidates` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceExpandCandidatesParamsCodec: StructCodec<ContentSourceExpandCandidatesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ExpandCandidatesParamsCodec.write(s.initStruct(0, 1, 10), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ExpandCandidatesParamsCodec.read(s.getStruct(0, 1, 10), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.expandCandidates` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceExpandCandidatesResultsCodec: StructCodec<ContentSourceExpandCandidatesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogHitsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogHitsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.purchaseHint` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourcePurchaseHintParamsCodec: StructCodec<ContentSourcePurchaseHintParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      PurchaseHintParamsCodec.write(s.initStruct(0, 1, 6), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: PurchaseHintParamsCodec.read(s.getStruct(0, 1, 6), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.purchaseHint` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourcePurchaseHintResultsCodec: StructCodec<ContentSourcePurchaseHintResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PurchaseHintReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PurchaseHintReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listDeals` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListDealsParamsCodec: StructCodec<ContentSourceListDealsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListDealsParamsCodec.write(s.initStruct(0, 1, 0), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListDealsParamsCodec.read(s.getStruct(0, 1, 0), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listDeals` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListDealsResultsCodec: StructCodec<ContentSourceListDealsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogHitsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogHitsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const ContentSourceHealthParamsCodec: StructCodec<ContentSourceHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `ContentSource.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceHealthResultsCodec: StructCodec<ContentSourceHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.diagnose` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const ContentSourceDiagnoseParamsCodec: StructCodec<ContentSourceDiagnoseParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `ContentSource.diagnose` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceDiagnoseResultsCodec: StructCodec<ContentSourceDiagnoseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DiagnoseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DiagnoseReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.catalogDetail` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceCatalogDetailParamsCodec: StructCodec<ContentSourceCatalogDetailParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      CatalogDetailParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: CatalogDetailParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.catalogDetail` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceCatalogDetailResultsCodec: StructCodec<ContentSourceCatalogDetailResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CatalogDetailReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CatalogDetailReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.revokeAccount` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceRevokeAccountParamsCodec: StructCodec<ContentSourceRevokeAccountParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      RevokeAccountParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: RevokeAccountParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.revokeAccount` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceRevokeAccountResultsCodec: StructCodec<ContentSourceRevokeAccountResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.purchaseHints` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourcePurchaseHintsParamsCodec: StructCodec<ContentSourcePurchaseHintsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      PurchaseHintsParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: PurchaseHintsParamsCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.purchaseHints` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourcePurchaseHintsResultsCodec: StructCodec<ContentSourcePurchaseHintsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PurchaseHintsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PurchaseHintsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.qualityOffers` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceQualityOffersParamsCodec: StructCodec<ContentSourceQualityOffersParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      QualityOffersParamsCodec.write(s.initStruct(0, 1, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: QualityOffersParamsCodec.read(s.getStruct(0, 1, 5), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.qualityOffers` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceQualityOffersResultsCodec: StructCodec<ContentSourceQualityOffersResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      QualityOffersReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: QualityOffersReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.refreshCredentials` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceRefreshCredentialsParamsCodec: StructCodec<ContentSourceRefreshCredentialsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      RefreshCredentialsParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: RefreshCredentialsParamsCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.refreshCredentials` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceRefreshCredentialsResultsCodec: StructCodec<ContentSourceRefreshCredentialsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      RefreshCredentialsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: RefreshCredentialsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.loginRequest` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginRequestParamsCodec: StructCodec<ContentSourceLoginRequestParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      SignInRequestCodec.write(s.initStruct(0, 0, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: SignInRequestCodec.read(s.getStruct(0, 0, 5), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.loginRequest` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceLoginRequestResultsCodec: StructCodec<ContentSourceLoginRequestResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SignInResponseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SignInResponseReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listSeries` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListSeriesParamsCodec: StructCodec<ContentSourceListSeriesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListSeriesParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListSeriesParamsCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listSeries` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListSeriesResultsCodec: StructCodec<ContentSourceListSeriesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EntityListingReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EntityListingReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listContributor` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListContributorParamsCodec: StructCodec<ContentSourceListContributorParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListContributorParamsCodec.write(s.initStruct(0, 2, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListContributorParamsCodec.read(s.getStruct(0, 2, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listContributor` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListContributorResultsCodec: StructCodec<ContentSourceListContributorResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EntityListingReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EntityListingReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listFeeds` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const ContentSourceListFeedsParamsCodec: StructCodec<ContentSourceListFeedsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `ContentSource.listFeeds` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListFeedsResultsCodec: StructCodec<ContentSourceListFeedsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FeedListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FeedListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.readFeed` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceReadFeedParamsCodec: StructCodec<ContentSourceReadFeedParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ReadFeedParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ReadFeedParamsCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.readFeed` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceReadFeedResultsCodec: StructCodec<ContentSourceReadFeedResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FeedPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FeedPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.readPersonalState` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceReadPersonalStateParamsCodec: StructCodec<ContentSourceReadPersonalStateParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ReadPersonalStateParamsCodec.write(s.initStruct(0, 0, 7), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ReadPersonalStateParamsCodec.read(s.getStruct(0, 0, 7), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.readPersonalState` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceReadPersonalStateResultsCodec: StructCodec<ContentSourceReadPersonalStateResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ReadPersonalStateReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ReadPersonalStateReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.writePersonalState` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceWritePersonalStateParamsCodec: StructCodec<ContentSourceWritePersonalStateParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      WritePersonalStateParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: WritePersonalStateParamsCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.writePersonalState` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceWritePersonalStateResultsCodec: StructCodec<ContentSourceWritePersonalStateResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WritePersonalStateReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WritePersonalStateReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listWantedTitles` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListWantedTitlesParamsCodec: StructCodec<ContentSourceListWantedTitlesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListWantedTitlesParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListWantedTitlesParamsCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `ContentSource.listWantedTitles` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ContentSourceListWantedTitlesResultsCodec: StructCodec<ContentSourceListWantedTitlesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      WantedTitlesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: WantedTitlesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const RemoteLibraryHealthParamsCodec: StructCodec<RemoteLibraryHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `RemoteLibrary.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryHealthResultsCodec: StructCodec<RemoteLibraryHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.start` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const RemoteLibraryStartParamsCodec: StructCodec<RemoteLibraryStartParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `RemoteLibrary.start` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryStartResultsCodec: StructCodec<RemoteLibraryStartResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.stop` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const RemoteLibraryStopParamsCodec: StructCodec<RemoteLibraryStopParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `RemoteLibrary.stop` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryStopResultsCodec: StructCodec<RemoteLibraryStopResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.diagnose` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const RemoteLibraryDiagnoseParamsCodec: StructCodec<RemoteLibraryDiagnoseParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `RemoteLibrary.diagnose` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryDiagnoseResultsCodec: StructCodec<RemoteLibraryDiagnoseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DiagnoseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DiagnoseReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.scanLibrary` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryScanLibraryParamsCodec: StructCodec<RemoteLibraryScanLibraryParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ScanLibraryParamsCodec.write(s.initStruct(0, 1, 0), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ScanLibraryParamsCodec.read(s.getStruct(0, 1, 0), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.scanLibrary` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryScanLibraryResultsCodec: StructCodec<RemoteLibraryScanLibraryResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.syncListening` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const RemoteLibrarySyncListeningParamsCodec: StructCodec<RemoteLibrarySyncListeningParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `RemoteLibrary.syncListening` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibrarySyncListeningResultsCodec: StructCodec<RemoteLibrarySyncListeningResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      SyncListeningReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: SyncListeningReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.pollEvents` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryPollEventsParamsCodec: StructCodec<RemoteLibraryPollEventsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      EventPollParamsCodec.write(s.initStruct(0, 1, 0), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: EventPollParamsCodec.read(s.getStruct(0, 1, 0), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.pollEvents` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryPollEventsResultsCodec: StructCodec<RemoteLibraryPollEventsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EventPollReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EventPollReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.ackEvents` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryAckEventsParamsCodec: StructCodec<RemoteLibraryAckEventsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      EventAckParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: EventAckParamsCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.ackEvents` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryAckEventsResultsCodec: StructCodec<RemoteLibraryAckEventsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.listeningSessions` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryListeningSessionsParamsCodec: StructCodec<RemoteLibraryListeningSessionsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListeningSessionsParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListeningSessionsParamsCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `RemoteLibrary.listeningSessions` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const RemoteLibraryListeningSessionsResultsCodec: StructCodec<RemoteLibraryListeningSessionsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ListeningSessionsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ListeningSessionsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `PluginCli.describe` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const PluginCliDescribeParamsCodec: StructCodec<PluginCliDescribeParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `PluginCli.describe` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginCliDescribeResultsCodec: StructCodec<PluginCliDescribeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CliSchemaReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CliSchemaReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `PluginCli.invoke` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginCliInvokeParamsCodec: StructCodec<PluginCliInvokeParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      CliInvokeParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: CliInvokeParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `PluginCli.invoke` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginCliInvokeResultsCodec: StructCodec<PluginCliInvokeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      CliInvokeReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: CliInvokeReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Oidc.clients` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const OidcClientsParamsCodec: StructCodec<OidcClientsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Oidc.clients` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const OidcClientsResultsCodec: StructCodec<OidcClientsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      OidcClientsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: OidcClientsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Oidc.authenticateUser` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const OidcAuthenticateUserParamsCodec: StructCodec<OidcAuthenticateUserParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      AuthenticateUserParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: AuthenticateUserParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Oidc.authenticateUser` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const OidcAuthenticateUserResultsCodec: StructCodec<OidcAuthenticateUserResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExternalUserReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExternalUserReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const MetadataProviderHealthParamsCodec: StructCodec<MetadataProviderHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `MetadataProvider.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderHealthResultsCodec: StructCodec<MetadataProviderHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.lookup` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderLookupParamsCodec: StructCodec<MetadataProviderLookupParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataLookupParamsCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataLookupParamsCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.lookup` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderLookupResultsCodec: StructCodec<MetadataProviderLookupResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataRecordsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataRecordsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.search` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderSearchParamsCodec: StructCodec<MetadataProviderSearchParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataSearchParamsCodec.write(s.initStruct(0, 1, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataSearchParamsCodec.read(s.getStruct(0, 1, 5), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.search` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderSearchResultsCodec: StructCodec<MetadataProviderSearchResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataRecordsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataRecordsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.chapters` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderChaptersParamsCodec: StructCodec<MetadataProviderChaptersParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataChaptersParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataChaptersParamsCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.chapters` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderChaptersResultsCodec: StructCodec<MetadataProviderChaptersResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataChaptersReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataChaptersReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.editions` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderEditionsParamsCodec: StructCodec<MetadataProviderEditionsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataEditionsParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataEditionsParamsCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.editions` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderEditionsResultsCodec: StructCodec<MetadataProviderEditionsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataEditionsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataEditionsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.passages` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderPassagesParamsCodec: StructCodec<MetadataProviderPassagesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataPassagesParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataPassagesParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.passages` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderPassagesResultsCodec: StructCodec<MetadataProviderPassagesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataPassagesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataPassagesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.person` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderPersonParamsCodec: StructCodec<MetadataProviderPersonParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataPersonParamsCodec.write(s.initStruct(0, 0, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataPersonParamsCodec.read(s.getStruct(0, 0, 5), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataProvider.person` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataProviderPersonResultsCodec: StructCodec<MetadataProviderPersonResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataPersonReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataPersonReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MediaDownloader.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const MediaDownloaderHealthParamsCodec: StructCodec<MediaDownloaderHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `MediaDownloader.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MediaDownloaderHealthResultsCodec: StructCodec<MediaDownloaderHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MediaDownloader.downloadMedia` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const MediaDownloaderDownloadMediaParamsCodec: StructCodec<MediaDownloaderDownloadMediaParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.params != null) {
      MediaDownloadParamsCodec.write(s.initStruct(0, 3, 2), v.params, caps);
    }
    if (v.sink != null) {
      s.setCap(1, caps.exportCap(v.sink));
    }
  },
  read(s, caps) {
    const out: MediaDownloaderDownloadMediaParams = {
      params: MediaDownloadParamsCodec.read(s.getStruct(0, 3, 2), caps),
    };
    const sinkValue = caps.importCap(s.getCapIndex(1)) as T.Destination;
    if (!(sinkValue == null)) {
      out.sink = sinkValue;
    }
    return out;
  },
};

/**
 * Wire codec for the `MediaDownloader.downloadMedia` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MediaDownloaderDownloadMediaResultsCodec: StructCodec<MediaDownloaderDownloadMediaResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DownloadResultsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DownloadResultsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataFiles.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const MetadataFilesHealthParamsCodec: StructCodec<MetadataFilesHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `MetadataFiles.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFilesHealthResultsCodec: StructCodec<MetadataFilesHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataFiles.parse` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFilesParseParamsCodec: StructCodec<MetadataFilesParseParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataFileParseParamsCodec.write(s.initStruct(0, 0, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataFileParseParamsCodec.read(s.getStruct(0, 0, 3), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataFiles.parse` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFilesParseResultsCodec: StructCodec<MetadataFilesParseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataFileParseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataFileParseReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataFiles.render` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFilesRenderParamsCodec: StructCodec<MetadataFilesRenderParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MetadataFileRenderParamsCodec.write(s.initStruct(0, 0, 5), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MetadataFileRenderParamsCodec.read(s.getStruct(0, 0, 5), caps),
    };
  },
};

/**
 * Wire codec for the `MetadataFiles.render` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const MetadataFilesRenderResultsCodec: StructCodec<MetadataFilesRenderResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      MetadataFileRenderReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: MetadataFileRenderReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const NotifierHealthParamsCodec: StructCodec<NotifierHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Notifier.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierHealthResultsCodec: StructCodec<NotifierHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.send` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierSendParamsCodec: StructCodec<NotifierSendParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifySendParamsCodec.write(s.initStruct(0, 0, 4), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifySendParamsCodec.read(s.getStruct(0, 0, 4), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.send` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierSendResultsCodec: StructCodec<NotifierSendResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifySendReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifySendReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.validateDestination` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierValidateDestinationParamsCodec: StructCodec<NotifierValidateDestinationParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifyValidateParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifyValidateParamsCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.validateDestination` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierValidateDestinationResultsCodec: StructCodec<NotifierValidateDestinationResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifyValidateReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifyValidateReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.checkDeliverability` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierCheckDeliverabilityParamsCodec: StructCodec<NotifierCheckDeliverabilityParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifyDeliverabilityParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifyDeliverabilityParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Notifier.checkDeliverability` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotifierCheckDeliverabilityResultsCodec: StructCodec<NotifierCheckDeliverabilityResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifyDeliverabilityReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifyDeliverabilityReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `NotificationRaiser.raise` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotificationRaiserRaiseParamsCodec: StructCodec<NotificationRaiserRaiseParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifyRaiseParamsCodec.write(s.initStruct(0, 1, 6), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifyRaiseParamsCodec.read(s.getStruct(0, 1, 6), caps),
    };
  },
};

/**
 * Wire codec for the `NotificationRaiser.raise` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotificationRaiserRaiseResultsCodec: StructCodec<NotificationRaiserRaiseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifyRaiseReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifyRaiseReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `NotificationRaiser.report` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotificationRaiserReportParamsCodec: StructCodec<NotificationRaiserReportParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NotifyReportParamsCodec.write(s.initStruct(0, 0, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NotifyReportParamsCodec.read(s.getStruct(0, 0, 1), caps),
    };
  },
};

/**
 * Wire codec for the `NotificationRaiser.report` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const NotificationRaiserReportResultsCodec: StructCodec<NotificationRaiserReportResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NotifyReportReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NotifyReportReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AiModels.health` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AiModelsHealthParamsCodec: StructCodec<AiModelsHealthParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AiModels.health` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiModelsHealthResultsCodec: StructCodec<AiModelsHealthResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HealthReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HealthReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AiModels.models` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AiModelsModelsParamsCodec: StructCodec<AiModelsModelsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AiModels.models` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiModelsModelsResultsCodec: StructCodec<AiModelsModelsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AiModelsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AiModelsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AiModels.run` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiModelsRunParamsCodec: StructCodec<AiModelsRunParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      AiRunParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: AiRunParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `AiModels.run` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiModelsRunResultsCodec: StructCodec<AiModelsRunResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AiRunReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AiRunReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AiRunner.run` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiRunnerRunParamsCodec: StructCodec<AiRunnerRunParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      AiRunParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: AiRunParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `AiRunner.run` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AiRunnerRunResultsCodec: StructCodec<AiRunnerRunResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AiRunReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AiRunReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Activity.list` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityListParamsCodec: StructCodec<ActivityListParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ActivityQueryCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ActivityQueryCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Activity.list` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityListResultsCodec: StructCodec<ActivityListResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ActivityListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ActivityListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Activity.change` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityChangeParamsCodec: StructCodec<ActivityChangeParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ActivityEditCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ActivityEditCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Activity.change` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const ActivityChangeResultsCodec: StructCodec<ActivityChangeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ActivityChangeReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ActivityChangeReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.list` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsListParamsCodec: StructCodec<PatronsListParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      PatronListParamsCodec.write(s.initStruct(0, 1, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: PatronListParamsCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.list` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsListResultsCodec: StructCodec<PatronsListResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PatronListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PatronListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.linkUrl` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsLinkUrlParamsCodec: StructCodec<PatronsLinkUrlParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      PatronLinkParamsCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: PatronLinkParamsCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.linkUrl` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsLinkUrlResultsCodec: StructCodec<PatronsLinkUrlResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PatronLinkUrlReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PatronLinkUrlReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.linked` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsLinkedParamsCodec: StructCodec<PatronsLinkedParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.externalId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      externalId: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Patrons.linked` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsLinkedResultsCodec: StructCodec<PatronsLinkedResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PatronLinkedReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PatronLinkedReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.unlink` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsUnlinkParamsCodec: StructCodec<PatronsUnlinkParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.externalId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      externalId: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Patrons.unlink` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsUnlinkResultsCodec: StructCodec<PatronsUnlinkResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.redeemCode` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsRedeemCodeParamsCodec: StructCodec<PatronsRedeemCodeParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      RedeemCodeParamsCodec.write(s.initStruct(0, 1, 4), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: RedeemCodeParamsCodec.read(s.getStruct(0, 1, 4), caps),
    };
  },
};

/**
 * Wire codec for the `Patrons.redeemCode` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PatronsRedeemCodeResultsCodec: StructCodec<PatronsRedeemCodeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      RedeemCodeReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: RedeemCodeReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.search` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibrarySearchParamsCodec: StructCodec<LibrarySearchParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      BookSearchCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: BookSearchCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Library.search` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibrarySearchResultsCodec: StructCodec<LibrarySearchResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      BookPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: BookPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.get` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryGetParamsCodec: StructCodec<LibraryGetParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      BookLookupCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: BookLookupCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Library.get` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryGetResultsCodec: StructCodec<LibraryGetResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      LibraryBookReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: LibraryBookReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.names` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryNamesParamsCodec: StructCodec<LibraryNamesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      NameQueryCodec.write(s.initStruct(0, 1, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: NameQueryCodec.read(s.getStruct(0, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Library.names` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryNamesResultsCodec: StructCodec<LibraryNamesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      NamePageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: NamePageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.downloads` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryDownloadsParamsCodec: StructCodec<LibraryDownloadsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      DownloadQueryCodec.write(s.initStruct(0, 1, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: DownloadQueryCodec.read(s.getStruct(0, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Library.downloads` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryDownloadsResultsCodec: StructCodec<LibraryDownloadsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DownloadPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DownloadPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.requestDownload` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryRequestDownloadParamsCodec: StructCodec<LibraryRequestDownloadParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      DownloadAskCodec.write(s.initStruct(0, 0, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: DownloadAskCodec.read(s.getStruct(0, 0, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Library.requestDownload` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryRequestDownloadResultsCodec: StructCodec<LibraryRequestDownloadResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DownloadAskReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DownloadAskReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.holdings` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryHoldingsParamsCodec: StructCodec<LibraryHoldingsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      HoldingQueryCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: HoldingQueryCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Library.holdings` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryHoldingsResultsCodec: StructCodec<LibraryHoldingsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      HoldingPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: HoldingPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.fingerprints` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryFingerprintsParamsCodec: StructCodec<LibraryFingerprintsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      FingerprintQueryCodec.write(s.initStruct(0, 1, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: FingerprintQueryCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.fingerprints` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryFingerprintsResultsCodec: StructCodec<LibraryFingerprintsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FingerprintPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FingerprintPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.fingerprint` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryFingerprintParamsCodec: StructCodec<LibraryFingerprintParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      FingerprintReadCodec.write(s.initStruct(0, 1, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: FingerprintReadCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.fingerprint` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryFingerprintResultsCodec: StructCodec<LibraryFingerprintResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      FingerprintBytesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: FingerprintBytesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.listings` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryListingsParamsCodec: StructCodec<LibraryListingsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ListingQueryCodec.write(s.initStruct(0, 1, 1), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ListingQueryCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Library.listings` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const LibraryListingsResultsCodec: StructCodec<LibraryListingsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ListingPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ListingPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.search` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverSearchParamsCodec: StructCodec<DiscoverSearchParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      StoreSearchCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: StoreSearchCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.search` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverSearchResultsCodec: StructCodec<DiscoverSearchResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      StoreBookPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: StoreBookPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.shelves` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverShelvesParamsCodec: StructCodec<DiscoverShelvesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.patronId ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      patronId: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Discover.shelves` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverShelvesResultsCodec: StructCodec<DiscoverShelvesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ShelfListReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ShelfListReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.shelf` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverShelfParamsCodec: StructCodec<DiscoverShelfParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      ShelfQueryCodec.write(s.initStruct(0, 1, 3), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: ShelfQueryCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.shelf` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverShelfResultsCodec: StructCodec<DiscoverShelfResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      StoreBookPageReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: StoreBookPageReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.matches` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverMatchesParamsCodec: StructCodec<DiscoverMatchesParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.params != null) {
      MatchQueryCodec.write(s.initStruct(0, 1, 2), v.params, caps);
    }
  },
  read(s, caps) {
    return {
      params: MatchQueryCodec.read(s.getStruct(0, 1, 2), caps),
    };
  },
};

/**
 * Wire codec for the `Discover.matches` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DiscoverMatchesResultsCodec: StructCodec<DiscoverMatchesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      BookMatchesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: BookMatchesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Database.openSession` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const DatabaseOpenSessionParamsCodec: StructCodec<DatabaseOpenSessionParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `Database.openSession` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DatabaseOpenSessionResultsCodec: StructCodec<DatabaseOpenSessionResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      AdapterSessionReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: AdapterSessionReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `Database.dropUnit` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DatabaseDropUnitParamsCodec: StructCodec<DatabaseDropUnitParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.unitRef ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      unitRef: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `Database.dropUnit` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const DatabaseDropUnitResultsCodec: StructCodec<DatabaseDropUnitResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.capabilities` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCapabilitiesParamsCodec: StructCodec<AdapterDatabaseSessionCapabilitiesParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.capabilities` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCapabilitiesResultsCodec: StructCodec<AdapterDatabaseSessionCapabilitiesResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbCapabilitiesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbCapabilitiesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.execute` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExecuteParamsCodec: StructCodec<AdapterDatabaseSessionExecuteParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      AdapterExecuteRequestCodec.write(s.initStruct(0, 2, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: AdapterExecuteRequestCodec.read(s.getStruct(0, 2, 7), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.execute` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExecuteResultsCodec: StructCodec<AdapterDatabaseSessionExecuteResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteResultReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteResultReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.close` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCloseParamsCodec: StructCodec<AdapterDatabaseSessionCloseParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.close` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCloseResultsCodec: StructCodec<AdapterDatabaseSessionCloseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.bootstrap` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionBootstrapParamsCodec: StructCodec<AdapterDatabaseSessionBootstrapParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.bootstrap` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionBootstrapResultsCodec: StructCodec<AdapterDatabaseSessionBootstrapResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbBootstrapReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbBootstrapReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.exportIdentity` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExportIdentityParamsCodec: StructCodec<AdapterDatabaseSessionExportIdentityParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.exportIdentity` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExportIdentityResultsCodec: StructCodec<AdapterDatabaseSessionExportIdentityResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IdentityExportReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IdentityExportReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.importIdentity` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionImportIdentityParamsCodec: StructCodec<AdapterDatabaseSessionImportIdentityParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    {
      const list = v.rows ?? [];
      const items = s.initStructList(0, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        IdentityHighWaterCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      rows: s.getStructList(0, 1, 1).map((item) => IdentityHighWaterCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.importIdentity` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionImportIdentityResultsCodec: StructCodec<AdapterDatabaseSessionImportIdentityResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.listUserRelations` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionListUserRelationsParamsCodec: StructCodec<AdapterDatabaseSessionListUserRelationsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.listUserRelations` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionListUserRelationsResultsCodec: StructCodec<AdapterDatabaseSessionListUserRelationsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      UserRelationsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: UserRelationsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.prepareUnitRestore` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionPrepareUnitRestoreParamsCodec: StructCodec<AdapterDatabaseSessionPrepareUnitRestoreParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.prepareUnitRestore` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionPrepareUnitRestoreResultsCodec: StructCodec<AdapterDatabaseSessionPrepareUnitRestoreResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.dropUserRelations` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionDropUserRelationsParamsCodec: StructCodec<AdapterDatabaseSessionDropUserRelationsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.names ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      names: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.dropUserRelations` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionDropUserRelationsResultsCodec: StructCodec<AdapterDatabaseSessionDropUserRelationsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.assertRestoreConstraints` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionAssertRestoreConstraintsParamsCodec: StructCodec<AdapterDatabaseSessionAssertRestoreConstraintsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.assertRestoreConstraints` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionAssertRestoreConstraintsResultsCodec: StructCodec<AdapterDatabaseSessionAssertRestoreConstraintsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.executeStreamed` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExecuteStreamedParamsCodec: StructCodec<AdapterDatabaseSessionExecuteStreamedParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      AdapterExecuteRequestCodec.write(s.initStruct(0, 2, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: AdapterExecuteRequestCodec.read(s.getStruct(0, 2, 7), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.executeStreamed` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExecuteStreamedResultsCodec: StructCodec<AdapterDatabaseSessionExecuteStreamedResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteStreamReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteStreamReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.openReadView` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionOpenReadViewParamsCodec: StructCodec<AdapterDatabaseSessionOpenReadViewParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.openReadView` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionOpenReadViewResultsCodec: StructCodec<AdapterDatabaseSessionOpenReadViewResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.openStagedUnit` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionOpenStagedUnitParamsCodec: StructCodec<AdapterDatabaseSessionOpenStagedUnitParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.openStagedUnit` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionOpenStagedUnitResultsCodec: StructCodec<AdapterDatabaseSessionOpenStagedUnitResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.executeOnHandle` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExecuteOnHandleParamsCodec: StructCodec<AdapterDatabaseSessionExecuteOnHandleParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.handle ?? "");
    if (v.request != null) {
      AdapterExecuteRequestCodec.write(s.initStruct(1, 2, 7), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      handle: s.getText(0),
      request: AdapterExecuteRequestCodec.read(s.getStruct(1, 2, 7), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.executeOnHandle` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExecuteOnHandleResultsCodec: StructCodec<AdapterDatabaseSessionExecuteOnHandleResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteResultReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteResultReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.exportHandleIdentity` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExportHandleIdentityParamsCodec: StructCodec<AdapterDatabaseSessionExportHandleIdentityParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.exportHandleIdentity` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionExportHandleIdentityResultsCodec: StructCodec<AdapterDatabaseSessionExportHandleIdentityResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      IdentityExportReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: IdentityExportReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.importHandleIdentity` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionImportHandleIdentityParamsCodec: StructCodec<AdapterDatabaseSessionImportHandleIdentityParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    s.setText(0, v.handle ?? "");
    {
      const list = v.rows ?? [];
      const items = s.initStructList(1, list.length, 1, 1);
      for (let i = 0; i < items.length; i++) {
        IdentityHighWaterCodec.write(items[i]!, list[i]!, caps);
      }
    }
  },
  read(s, caps) {
    return {
      handle: s.getText(0),
      rows: s.getStructList(1, 1, 1).map((item) => IdentityHighWaterCodec.read(item, caps)),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.importHandleIdentity` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionImportHandleIdentityResultsCodec: StructCodec<AdapterDatabaseSessionImportHandleIdentityResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.assertHandleConstraints` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionAssertHandleConstraintsParamsCodec: StructCodec<AdapterDatabaseSessionAssertHandleConstraintsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.assertHandleConstraints` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionAssertHandleConstraintsResultsCodec: StructCodec<AdapterDatabaseSessionAssertHandleConstraintsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.commitStagedUnit` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCommitStagedUnitParamsCodec: StructCodec<AdapterDatabaseSessionCommitStagedUnitParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.commitStagedUnit` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCommitStagedUnitResultsCodec: StructCodec<AdapterDatabaseSessionCommitStagedUnitResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      StagedUnitCommitReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: StagedUnitCommitReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.closeHandle` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCloseHandleParamsCodec: StructCodec<AdapterDatabaseSessionCloseHandleParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.closeHandle` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCloseHandleResultsCodec: StructCodec<AdapterDatabaseSessionCloseHandleResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.subscribe` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionSubscribeParamsCodec: StructCodec<AdapterDatabaseSessionSubscribeParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setTextList(0, v.channels ?? []);
  },
  read(s, caps) {
    void caps;
    return {
      channels: s.getTextList(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.subscribe` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionSubscribeResultsCodec: StructCodec<AdapterDatabaseSessionSubscribeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbSubscriptionReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbSubscriptionReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.awaitNotifications` params envelope (1 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionAwaitNotificationsParamsCodec: StructCodec<AdapterDatabaseSessionAwaitNotificationsParams> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.subscription ?? "");
    s.setUint32(0, v.waitMs ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      subscription: s.getText(0),
      waitMs: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.awaitNotifications` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionAwaitNotificationsResultsCodec: StructCodec<AdapterDatabaseSessionAwaitNotificationsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbNotificationsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbNotificationsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.unsubscribe` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionUnsubscribeParamsCodec: StructCodec<AdapterDatabaseSessionUnsubscribeParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.subscription ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      subscription: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.unsubscribe` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionUnsubscribeResultsCodec: StructCodec<AdapterDatabaseSessionUnsubscribeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.openSnapshot` params envelope (1 data words, 0 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionOpenSnapshotParamsCodec: StructCodec<AdapterDatabaseSessionOpenSnapshotParams> = {
  dataWords: 1,
  pointerCount: 0,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.lifetimeMillis ?? 0);
  },
  read(s, caps) {
    void caps;
    return {
      lifetimeMillis: s.getUint32(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.openSnapshot` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionOpenSnapshotResultsCodec: StructCodec<AdapterDatabaseSessionOpenSnapshotResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.beginTransaction` params envelope (1 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionBeginTransactionParamsCodec: StructCodec<AdapterDatabaseSessionBeginTransactionParams> = {
  dataWords: 1,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setUint32(0, v.lifetimeMillis ?? 0);
    s.setText(0, v.label ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      lifetimeMillis: s.getUint32(0),
      label: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.beginTransaction` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionBeginTransactionResultsCodec: StructCodec<AdapterDatabaseSessionBeginTransactionResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbUnitHandleReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbUnitHandleReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.commitTransaction` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCommitTransactionParamsCodec: StructCodec<AdapterDatabaseSessionCommitTransactionParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.commitTransaction` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionCommitTransactionResultsCodec: StructCodec<AdapterDatabaseSessionCommitTransactionResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.rollbackTransaction` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionRollbackTransactionParamsCodec: StructCodec<AdapterDatabaseSessionRollbackTransactionParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.handle ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      handle: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `AdapterDatabaseSession.rollbackTransaction` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const AdapterDatabaseSessionRollbackTransactionResultsCodec: StructCodec<AdapterDatabaseSessionRollbackTransactionResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `GuestDatabase.execute` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseExecuteParamsCodec: StructCodec<GuestDatabaseExecuteParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ExecuteRequestCodec.write(s.initStruct(0, 1, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ExecuteRequestCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `GuestDatabase.execute` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseExecuteResultsCodec: StructCodec<GuestDatabaseExecuteResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteResultReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteResultReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `GuestDatabase.close` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const GuestDatabaseCloseParamsCodec: StructCodec<GuestDatabaseCloseParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `GuestDatabase.close` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseCloseResultsCodec: StructCodec<GuestDatabaseCloseResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `GuestDatabase.limits` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const GuestDatabaseLimitsParamsCodec: StructCodec<GuestDatabaseLimitsParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `GuestDatabase.limits` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseLimitsResultsCodec: StructCodec<GuestDatabaseLimitsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DbCapabilitiesReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DbCapabilitiesReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `GuestDatabase.executeStreamed` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseExecuteStreamedParamsCodec: StructCodec<GuestDatabaseExecuteStreamedParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.request != null) {
      ExecuteRequestCodec.write(s.initStruct(0, 1, 3), v.request, caps);
    }
  },
  read(s, caps) {
    return {
      request: ExecuteRequestCodec.read(s.getStruct(0, 1, 3), caps),
    };
  },
};

/**
 * Wire codec for the `GuestDatabase.executeStreamed` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const GuestDatabaseExecuteStreamedResultsCodec: StructCodec<GuestDatabaseExecuteStreamedResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      ExecuteStreamReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: ExecuteStreamReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `PluginWorker.describe` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const PluginWorkerDescribeParamsCodec: StructCodec<PluginWorkerDescribeParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `PluginWorker.describe` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginWorkerDescribeResultsCodec: StructCodec<PluginWorkerDescribeResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      DescribeReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: DescribeReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `PluginWorker.open` params envelope (0 data words, 2 pointers).
 *
 * @internal
 */
export const PluginWorkerOpenParamsCodec: StructCodec<PluginWorkerOpenParams> = {
  dataWords: 0,
  pointerCount: 2,
  write(s, v, caps) {
    if (v.invocation != null) {
      InvocationCodec.write(s.initStruct(0, 2, 4), v.invocation, caps);
    }
    if (v.bindings != null) {
      BindingsCodec.write(s.initStruct(1, 0, 24), v.bindings, caps);
    }
  },
  read(s, caps) {
    return {
      invocation: InvocationCodec.read(s.getStruct(0, 2, 4), caps),
      bindings: BindingsCodec.read(s.getStruct(1, 0, 24), caps),
    };
  },
};

/**
 * Wire codec for the `PluginWorker.open` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginWorkerOpenResultsCodec: StructCodec<PluginWorkerOpenResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EntrypointsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EntrypointsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `PluginWorker.shutdown` params envelope (0 data words, 0 pointers).
 *
 * @internal
 */
export const PluginWorkerShutdownParamsCodec: StructCodec<PluginWorkerShutdownParams> = {
  dataWords: 0,
  pointerCount: 0,
  write(s, v, caps) {
    void s;
    void v;
    void caps;
  },
  read(s, caps) {
    void caps;
    void s;
    return {};
  },
};

/**
 * Wire codec for the `PluginWorker.shutdown` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginWorkerShutdownResultsCodec: StructCodec<PluginWorkerShutdownResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      EmptyReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: EmptyReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};

/**
 * Wire codec for the `PluginWorker.databaseMigrations` params envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginWorkerDatabaseMigrationsParamsCodec: StructCodec<PluginWorkerDatabaseMigrationsParams> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    void caps;
    s.setText(0, v.binding ?? "");
  },
  read(s, caps) {
    void caps;
    return {
      binding: s.getText(0),
    };
  },
};

/**
 * Wire codec for the `PluginWorker.databaseMigrations` results envelope (0 data words, 1 pointers).
 *
 * @internal
 */
export const PluginWorkerDatabaseMigrationsResultsCodec: StructCodec<PluginWorkerDatabaseMigrationsResults> = {
  dataWords: 0,
  pointerCount: 1,
  write(s, v, caps) {
    if (v.result != null) {
      PluginMigrationsReplyCodec.write(s.initStruct(0, 1, 1), v.result, caps);
    }
  },
  read(s, caps) {
    return {
      result: PluginMigrationsReplyCodec.read(s.getStruct(0, 1, 1), caps),
    };
  },
};
