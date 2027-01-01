import assert from "node:assert/strict";
import type { MenuComponent } from "../render-parts.ts";

/** Read the sent Discord payload, checking native layout and actionable result order. */
export function sections(body: Record<string, unknown>) {
  assert.equal(body["flags"], 32768);
  assert.ok(!("embeds" in body || "content" in body || "poll" in body));
  const all = body["components"] as {
    type: number;
    content?: string;
    components: {
      type: number;
      custom_id?: string;
      content?: string;
      components?: { content: string }[];
      accessory?: { custom_id?: string };
    }[];
  }[];
  const panels = all.filter((entry) => entry.type === 17);
  const parts = panels.flatMap((panel) => panel.components);
  const actions = all.filter((entry) => entry.type === 1) as {
    components: (MenuComponent | { type: 2; custom_id: string })[];
  }[];
  assert.ok(panels.length);
  const menu = actions.at(-1)?.components[0];
  assert.ok(menu?.type === 3 && menu.custom_id === "suits");
  const direct = parts.flatMap((c) => (c.accessory?.custom_id ? [c.accessory.custom_id] : []));
  assert.ok(direct.length >= 1 && direct.length <= 5);
  assert.ok(direct.every((id) => id.startsWith("details:")));
  const text = [...all.filter((entry) => entry.type === 10), ...parts]
    .flatMap((c) => c.content ?? c.components?.[0]?.content ?? [])
    .join("\n");
  const buttons = actions.flatMap((row) => row.components.map((c) => c.custom_id));
  return { text, titles: menu.options.map((o) => o.label), buttons, menu, direct };
}
