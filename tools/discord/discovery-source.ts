// Only Discord's signed source message can supply a result set. Reuse public
// work IDs and plain menu labels. Never copy a query, embed or private handle.
import { isObject } from "./library-key.ts";
import { oneLine, type MenuComponent } from "./render-parts.ts";

/** State recovered for this interaction only. */
export interface Source {
  /** Components V2 cannot be replaced with an embed. */
  readonly layout: boolean;
  /** A private edit is safe only for this same participant. */
  readonly personal: boolean;
  /** The public works displayed on the source message. */
  readonly menu?: MenuComponent;
  /** A proposal control was present on the club's original list. */
  readonly club: boolean;
}

/** Read public choices from the original top-level select, never from modal or button values. */
function choices(value: unknown): MenuComponent | undefined {
  if (!isObject(value) || value["type"] !== 3 || value["custom_id"] !== "suits") return undefined;
  const raw = value["options"];
  if (!Array.isArray(raw) || !raw.length || raw.length > 10) return undefined;
  const options: MenuComponent["options"][number][] = [];
  for (const entry of raw as unknown[]) {
    if (!isObject(entry)) return undefined;
    const { label, value: id, description } = entry;
    if (
      typeof id !== "string" ||
      !/^W[0-9A-HJKMNP-TV-Z]{26}$/.test(id) ||
      options.some((o) => o.value === id)
    )
      return undefined;
    if (typeof label !== "string" || label.length > 100 || !oneLine(label, 100)) return undefined;
    const info = typeof description === "string" ? oneLine(description, 100) : "";
    options.push({ label: oneLine(label, 100), value: id, ...(info ? { description: info } : {}) });
  }
  return {
    type: 3,
    custom_id: "suits",
    placeholder: "View another book",
    min_values: 1,
    max_values: 1,
    options,
  };
}

/** Check application and viewer before offering any in-place change. */
export function sourceOf(
  message: unknown,
  application: string,
  user: string,
  direct: boolean,
): Source | undefined {
  if (!isObject(message) || message["application_id"] !== application) return undefined;
  const { flags, components, interaction_metadata: meta } = message;
  if (
    typeof flags !== "number" ||
    !Number.isSafeInteger(flags) ||
    flags < 0 ||
    flags > 0xffff_ffff ||
    !Array.isArray(components) ||
    components.length > 40
  )
    return undefined;
  const actor = isObject(meta) ? meta["user"] : undefined;
  const personal = (direct || (flags & 64) !== 0) && isObject(actor) && actor["id"] === user;
  let menu: MenuComponent | undefined;
  let club = false;
  for (const row of components as unknown[]) {
    if (!isObject(row) || row["type"] !== 1) continue;
    const items = row["components"];
    if (!Array.isArray(items) || items.length > 5) continue;
    if (items.length === 1) menu ??= choices(items[0]);
    if (
      items.some(
        (item: unknown) => isObject(item) && item["type"] === 2 && item["custom_id"] === "propose",
      )
    )
      club = true;
  }
  return { personal, layout: (flags & 32768) !== 0, club, ...(menu ? { menu } : {}) };
}
