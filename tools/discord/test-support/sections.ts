import assert from "node:assert/strict";
import type { MenuComponent } from "../render-parts.ts";

/** Read the sent Discord payload, checking native layout and actionable result order. */
export function sections(body: Record<string, unknown>) {
  assert.equal(body["flags"], 32768);
  assert.ok(!("embeds" in body || "content" in body || "poll" in body));
  const [panel, ...actions] = body["components"] as [
    {
      type: number;
      components: {
        type: number;
        content?: string;
        components?: { content: string }[];
        accessory?: { custom_id?: string; label?: string };
      }[];
    },
    ...{ type: number; components: (MenuComponent | { type: 2; custom_id: string })[] }[],
  ];
  assert.equal(panel.type, 17);
  const menu = actions.at(-1)?.components[0];
  assert.ok(menu?.type === 3 && menu.custom_id === "suits");
  const direct = panel.components.flatMap((c) =>
    c.accessory?.custom_id ? [c.accessory.custom_id] : [],
  );
  assert.ok(direct.length >= 1 && direct.length <= 3);
  assert.ok(direct.every((id) => id.startsWith("details:")));
  const text = panel.components
    .flatMap((c) => c.content ?? c.components?.[0]?.content ?? [])
    .join("\n");
  const buttons = actions.flatMap((row) => row.components.map((c) => c.custom_id));
  return { text, titles: menu.options.map((o) => o.label), buttons, menu, direct };
}
