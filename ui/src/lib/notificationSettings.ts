/**
 * Where notifications go outside the app: the library's channels and rules,
 * which administrators set (`/api/notifications/*`), and a patron's own
 * addresses and choices (`/api/me/notifications`).
 */

import { parseJson } from "@/lib/api";
import { outcomeWords, type DeliveryOutcomeView } from "@/lib/deliveries";
import { liveFetch as fetch } from "@/lib/liveFetch";
import type { NotificationSeverity } from "@/lib/notifications";

/** The built-in target that puts an operational notification in the staff's bells. */
export const IN_APP = "in-app";

/** The host's test notification, sent to one channel and never routed. */
const TEST_TYPE = "test";

/** A role an offer can be open from, the lowest first. */
export type OfferRole = "member" | "administrator" | "owner";

/** Every {@link OfferRole}, the lowest first, with how the page names it. */
export const OFFER_ROLES: readonly { role: OfferRole; label: string }[] = [
  { role: "member", label: "Every patron" },
  { role: "administrator", label: "Administrators and Owners" },
  { role: "owner", label: "Owners only" },
];

/** Every severity, the least urgent first, with what routing from it means. */
export const SEVERITIES: readonly { severity: NotificationSeverity; label: string }[] = [
  { severity: "info", label: "Everything" },
  { severity: "warning", label: "Warnings and worse" },
  { severity: "critical", label: "Critical only" },
];

/** One kind of notification. */
export interface NotificationKind {
  /** Type id. */
  id: string;
  /** `operational` goes to channels; `patron` is offered to patrons. */
  audience: string;
  /** Its name. */
  title: string;
  /** The plugin that raises it; empty for Bookclerk's own. */
  source: string;
  /** The lowest role it may be offered to; `null` for an operational type. */
  lowest_role: OfferRole | null;
}

/** One field of a patron's own address. */
export interface AddressField {
  /** Key in the address. */
  key: string;
  /** Label on the form. */
  label: string;
  /** Whether it must be filled in. */
  required: boolean;
  /** Whether it is a secret, shown masked. */
  secret: boolean;
}

/** One notifier instance. */
export interface Notifier {
  /** Plugin instance id. */
  plugin_instance_id: string;
  /** Its name. */
  name: string;
  /** Whether it can carry a library channel. */
  channel: boolean;
  /** Whether patrons can add their own address on it. */
  personal: boolean;
  /** What a patron enters for an address. */
  address_fields: AddressField[];
}

/** A channel, or a patron's own address. The address itself is never read back. */
export interface Destination {
  /** Destination id. */
  id: string;
  /** The notifier instance that carries it. */
  plugin_instance_id: string;
  /** Its name. */
  label: string;
  /** When repeated failures paused it; `null` while active. */
  paused_at: string | null;
  /** Why it was paused. */
  paused_reason: string | null;
}

/** One rule: a channel, or {@link IN_APP}, and how urgent a notification must be. */
export interface NotificationRoute {
  /** The channel. */
  destination_id: string;
  /** Less urgent ones skip it. */
  min_severity: NotificationSeverity;
}

/** One notifier patrons may pick for one kind. */
export interface NotificationOffer {
  /** The notifier instance. */
  plugin_instance_id: string;
  /** Whether a patron who chose nothing gets the kind there. */
  default_on: boolean;
  /** The lowest role it is open to. */
  min_role: OfferRole;
}

/** One send in the delivery log. */
export interface Delivery extends DeliveryOutcomeView {
  /** Delivery id. */
  id: string;
  /** What it said. */
  title: string;
  /** Where it went. */
  destination_id: string;
  /** When it was made. */
  created_at: string;
}

/** Everything the administrators' page shows. */
export interface LibraryNotifications {
  /** Every kind of notification. */
  types: NotificationKind[];
  /** The installed notifiers. */
  notifiers: Notifier[];
  /** The library's channels, oldest first. */
  channels: Destination[];
  /** Kind to its rules. */
  routes: Record<string, NotificationRoute[]>;
  /** Kind to its offers. */
  offers: Record<string, NotificationOffer[]>;
}

/** One kind a patron can have sent to them, and what they chose. */
export interface PatronKind {
  /** Type id. */
  id: string;
  /** Its name. */
  title: string;
  /** The notifiers it can go through. */
  offers: { plugin_instance_id: string; name: string; default_on: boolean }[];
  /**
   * Whether it is raised only once the patron asks: until then it is not in
   * the bell either, and `enabled` says whether they asked.
   */
  on_request: boolean;
  /** Whether the patron made a choice; without one the defaults apply. */
  chosen: boolean;
  /** Whether it goes anywhere but the bell. */
  enabled: boolean;
  /** The addresses chosen. */
  destination_ids: string[];
}

/** A patron's own notification settings. */
export interface PatronNotifications {
  /** The kinds they can have sent. */
  types: PatronKind[];
  /** Their addresses. */
  destinations: Destination[];
  /** The notifiers they can add an address on. */
  notifiers: Notifier[];
}

/**
 * Sends one request.
 *
 * @param method - HTTP method.
 * @param path - Path under `/api`.
 * @param body - JSON body, when the request has one.
 * @returns The answer, or `undefined` for one without a body.
 */
async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(`/api${path}`, {
    method,
    credentials: "include",
    ...(body === undefined
      ? {}
      : { headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) }),
  });
  if (res.status === 204) return undefined as T;
  return parseJson<T>(res);
}

/**
 * Reads the administrators' page.
 *
 * @returns The kinds, notifiers, channels, rules and offers.
 */
export async function readLibraryNotifications(): Promise<LibraryNotifications> {
  const [catalog, channels, routes, offers] = await Promise.all([
    request<{ types: NotificationKind[]; notifiers: Notifier[] }>("GET", "/notifications/catalog"),
    request<{ channels: Destination[] }>("GET", "/notifications/channels"),
    request<{ routes: Record<string, NotificationRoute[]> }>("GET", "/notifications/routes"),
    request<{ offers: Record<string, NotificationOffer[]> }>("GET", "/notifications/offers"),
  ]);
  return {
    types: catalog.types,
    notifiers: catalog.notifiers,
    channels: channels.channels,
    routes: routes.routes,
    offers: offers.offers,
  };
}

/**
 * Makes a channel.
 *
 * @param instanceId - The notifier that carries it.
 * @param label - Its name.
 */
export async function addChannel(instanceId: string, label: string): Promise<void> {
  await request("POST", "/notifications/channels", { plugin_instance_id: instanceId, label });
}

/**
 * Renames a channel.
 *
 * @param id - The channel.
 * @param label - Its new name.
 */
export async function renameChannel(id: string, label: string): Promise<void> {
  await request("PATCH", `/notifications/channels/${encodeURIComponent(id)}`, { label });
}

/**
 * Removes a channel with its rules.
 *
 * @param id - The channel.
 */
export async function removeChannel(id: string): Promise<void> {
  await request("DELETE", `/notifications/channels/${encodeURIComponent(id)}`);
}

/**
 * Sends to a paused channel again.
 *
 * @param id - The channel.
 */
export async function resumeChannel(id: string): Promise<void> {
  await request("POST", `/notifications/channels/${encodeURIComponent(id)}/resume`, {});
}

/**
 * Sends a channel the test notification.
 *
 * @param id - The channel.
 * @returns The delivery to follow with {@link readDeliveries}.
 */
export async function testChannel(id: string): Promise<string> {
  const path = `/notifications/channels/${encodeURIComponent(id)}/test`;
  return (await request<{ delivery_id: string }>("POST", path, {})).delivery_id;
}

/**
 * Reads the newest sends to channels. What a patron has sent to themselves is
 * theirs, so it is not asked for.
 *
 * @param limit - How many.
 * @param destinationId - Only this channel's, when given.
 * @returns The sends, newest first.
 */
export async function readDeliveries(limit: number, destinationId?: string): Promise<Delivery[]> {
  const query = new URLSearchParams({ kind: "channel", limit: String(limit) });
  if (destinationId !== undefined) query.set("destination_id", destinationId);
  const path = `/notifications/deliveries?${query.toString()}`;
  return (await request<{ deliveries: Delivery[] }>("GET", path)).deliveries;
}

/**
 * Replaces where one operational kind goes.
 *
 * @param type - The kind.
 * @param routes - Its rules; none sends it nowhere.
 */
export async function saveRoutes(type: string, routes: NotificationRoute[]): Promise<void> {
  await request("PUT", `/notifications/routes/${encodeURIComponent(type)}`, { routes });
}

/**
 * Replaces what patrons may pick for one kind.
 *
 * @param type - The kind.
 * @param offers - Its offers; none keeps it in the bell.
 */
export async function saveOffers(type: string, offers: NotificationOffer[]): Promise<void> {
  await request("PUT", `/notifications/offers/${encodeURIComponent(type)}`, { offers });
}

/**
 * Reads the signed-in patron's own settings.
 *
 * @returns The kinds, addresses and notifiers.
 */
export async function readPatronNotifications(): Promise<PatronNotifications> {
  return request("GET", "/me/notifications");
}

/**
 * Adds an address of the patron's own. The notifier checks it first.
 *
 * @param instanceId - The notifier.
 * @param address - What was typed, by field; empty fields are left out.
 * @param label - A name for it; blank takes the notifier's own.
 */
export async function addAddress(
  instanceId: string,
  address: Record<string, string>,
  label: string,
): Promise<void> {
  const filled = Object.entries(address)
    .map(([key, value]) => [key, value.trim()] as const)
    .filter(([, value]) => value !== "");
  await request("POST", "/me/notifications/destinations", {
    plugin_instance_id: instanceId,
    address: Object.fromEntries(filled),
    ...(label.trim() === "" ? {} : { label: label.trim() }),
  });
}

/**
 * Removes one of the patron's addresses.
 *
 * @param id - The address.
 */
export async function removeAddress(id: string): Promise<void> {
  await request("DELETE", `/me/notifications/destinations/${encodeURIComponent(id)}`);
}

/**
 * Sends to a paused address again.
 *
 * @param id - The address.
 */
export async function resumeAddress(id: string): Promise<void> {
  await request("POST", `/me/notifications/destinations/${encodeURIComponent(id)}/resume`, {});
}

/**
 * Sets which of the patron's addresses one kind goes to.
 *
 * @param type - The kind.
 * @param ids - The addresses; none keeps it in the bell.
 * @param enabled - Whether the patron wants it; only a kind raised on
 *   request is wanted without an address.
 */
export async function saveChoice(
  type: string,
  ids: string[],
  enabled: boolean = ids.length > 0,
): Promise<void> {
  await request("PUT", `/me/notifications/choices/${encodeURIComponent(type)}`, {
    enabled,
    destination_ids: enabled ? ids : [],
  });
}

/**
 * Drops the patron's choice for one kind, so the library's defaults apply.
 *
 * @param type - The kind.
 */
export async function clearChoice(type: string): Promise<void> {
  await request("DELETE", `/me/notifications/choices/${encodeURIComponent(type)}`);
}

/**
 * The kinds administrators send to channels.
 *
 * @param types - Every kind.
 * @returns The operational ones, without the test.
 */
export function channelKinds(types: readonly NotificationKind[]): NotificationKind[] {
  return types.filter((type) => type.audience === "operational" && type.id !== TEST_TYPE);
}

/**
 * The kinds administrators offer to patrons.
 *
 * @param types - Every kind.
 * @returns The patron ones.
 */
export function patronKinds(types: readonly NotificationKind[]): NotificationKind[] {
  return types.filter((type) => type.audience === "patron");
}

/**
 * The roles one kind may be offered to.
 *
 * @param kind - The kind.
 * @returns Its lowest role and those above it.
 */
export function rolesFor(kind: NotificationKind): typeof OFFER_ROLES {
  const lowest = OFFER_ROLES.findIndex(({ role }) => role === (kind.lowest_role ?? "member"));
  // A role this page does not know offers the least.
  return OFFER_ROLES.slice(lowest < 0 ? OFFER_ROLES.length - 1 : lowest);
}

/**
 * The addresses one kind can go to: those on a notifier offered for it.
 *
 * @param kind - The kind.
 * @param destinations - The patron's addresses.
 * @returns The ones that would be used.
 */
export function addressesFor(
  kind: PatronKind,
  destinations: readonly Destination[],
): Destination[] {
  const offered = new Set(kind.offers.map((offer) => offer.plugin_instance_id));
  return destinations.filter((d) => offered.has(d.plugin_instance_id));
}

/**
 * The addresses one kind goes to now: what the patron chose, or else the
 * library's defaults.
 *
 * @param kind - The kind.
 * @param destinations - The patron's addresses.
 * @returns The ids of the addresses, in the patron's order.
 */
export function addressesInUse(kind: PatronKind, destinations: readonly Destination[]): string[] {
  const usable = addressesFor(kind, destinations);
  if (kind.chosen) {
    if (!kind.enabled) return [];
    return usable.filter((d) => kind.destination_ids.includes(d.id)).map((d) => d.id);
  }
  const byDefault = new Set(
    kind.offers.filter((offer) => offer.default_on).map((offer) => offer.plugin_instance_id),
  );
  return usable.filter((d) => byDefault.has(d.plugin_instance_id)).map((d) => d.id);
}

/**
 * A short list of names for the end of a row.
 *
 * @param names - The names.
 * @param none - What to say when there are none.
 * @returns One name, two, or a count.
 */
export function namesInShort(names: readonly string[], none: string): string {
  if (names.length === 0) return none;
  return names.length <= 2 ? names.join(" and ") : `${names.length} places`;
}

/** How the page names the end of a send. */
const STATES: Record<Delivery["state"], string> = {
  pending: "On its way",
  accepted: "Handed over",
  delivered: "Sent",
  ambiguous: "Not certain",
  failed: "Failed",
  dropped: "Not sent",
};

/**
 * How a send fared, for the list of newest sends.
 *
 * @param delivery - The send.
 * @returns What the service reported later, or else how the send ended, and
 *   what follows it on the line: a full stop and the reason, if any.
 */
export function sendOutcome(delivery: Delivery): { label: string; detail: string } {
  if (delivery.report) {
    const words = outcomeWords(delivery);
    return { label: words.label, detail: words.detail ? `.${because(words.detail)}` : "" };
  }
  return {
    label: STATES[delivery.state],
    detail: delivery.reason ? `.${because(delivery.reason)}` : "",
  };
}

/**
 * What the page says once a test has ended.
 *
 * @param delivery - The test's send, no longer pending.
 * @param channel - The channel's name.
 * @returns The notice or the error to show.
 */
export function testResult(
  delivery: Delivery,
  channel: string,
): { error?: string; notice?: string } {
  switch (delivery.state) {
    case "delivered":
      return { notice: `The test reached ${channel}.` };
    case "accepted":
      return {
        notice: `The service behind ${channel} took the test. Look there to see that it arrived.`,
      };
    case "ambiguous":
      return {
        notice: `The service behind ${channel} did not answer, so the test may or may not have arrived. Look there before you send another.`,
      };
    case "pending":
    case "failed":
    case "dropped":
      return { error: `The test did not reach ${channel}.${because(delivery.reason)}` };
  }
}

/**
 * A plugin's reason for something, as a sentence.
 *
 * @param reason - The reason, if it gave one.
 * @returns The sentence.
 */
function because(reason: string | null): string {
  if (!reason) return "";
  return ` ${reason.charAt(0).toUpperCase()}${reason.slice(1).replace(/\.+$/, "")}.`;
}
