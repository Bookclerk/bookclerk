import type { PortalConnection, PortalConnectionPermission } from "@/lib/api";

/** A setting the Accounts page changes on one connection. */
export type ConnectionPatch = Partial<Pick<PortalConnection, "pace" | "personal_sync" | "scan">> & {
  /** One answered permission; the connection's other permissions keep their answers. */
  permission?: PortalConnectionPermission;
};

/** One numbered setting change, kept so a read that started before it keeps it. */
export interface ConnectionEdit {
  /** Order of the change on the page. */
  seq: number;
  /** The connection's plugin. */
  plugin_key: string;
  /** The connection's store account. */
  account_id: string;
  /** The changed setting. */
  patch: ConnectionPatch;
}

/** Most setting changes kept for reads in flight; reads finish long before this many. */
export const MAX_KEPT_EDITS = 50;

/**
 * Applies one change to a connection.
 *
 * @param connection - The connection as shown.
 * @param patch - The changed setting.
 * @returns The changed connection.
 */
function patched(connection: PortalConnection, patch: ConnectionPatch): PortalConnection {
  const { permission, ...settings } = patch;
  const next = { ...connection, ...settings };
  if (permission) {
    next.permissions = next.permissions.map((one) =>
      one.permission === permission.permission ? permission : one,
    );
  }
  return next;
}

/**
 * Lays the changes made after `since` over a connections list.
 *
 * @param list - The connections as read or shown.
 * @param edits - The changes the page made, oldest first.
 * @param since - Changes numbered up to this were already in place when the list was read.
 * @returns The list with each later change applied to its connection.
 */
export function withEditsSince(
  list: PortalConnection[],
  edits: ConnectionEdit[],
  since: number,
): PortalConnection[] {
  const later = edits.filter((edit) => edit.seq > since);
  if (later.length === 0) {
    return list;
  }
  return list.map((item) =>
    later.reduce(
      (acc, edit) =>
        edit.plugin_key === acc.plugin_key && edit.account_id === acc.account_id
          ? patched(acc, edit.patch)
          : acc,
      item,
    ),
  );
}
