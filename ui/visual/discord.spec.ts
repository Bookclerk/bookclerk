// One screenshot per short conversation, using the exact payloads produced in the Workers tests.
// Run the fixture generator in plain Node. It needs no installed Workers packages or credentials.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { expect, test } from "@playwright/test";
import { renderReply } from "./discord-render.ts";

interface Reply {
  id: string;
  command: string;
  private: boolean;
  payload: unknown;
  radar?: string;
}
const script = join(import.meta.dirname, "../../tools/discord/test-support/gallery-cli.ts");
const samples = JSON.parse(
  execFileSync(process.execPath, [script], { encoding: "utf8", maxBuffer: 4 * 1024 * 1024 }),
) as Reply[];
const mark = readFileSync(join(import.meta.dirname, "../public/mark-64.png")).toString("base64");
const css = readFileSync(join(import.meta.dirname, "discord.css"), "utf8");

/** Group similar states so reviewers see the change in context. Never filter out a reply. */
function group({ id, command }: Reply): string {
  if (id.endsWith("-prompt") || id.endsWith("-suggestions")) return "inputs";
  switch (command) {
    case "book":
      if (id.includes("-library-")) return "library";
      if (id.includes("-pricing-") || id.includes("-wishlist-")) return "pricing";
      if (id.includes("-private-")) return "private";
      return "book";
    case "podcasts":
      if (/^podcasts-(shows|episodes|single)/.test(id)) return "podcast-search";
      if (/^podcasts-(episode-|episode$|directory)/.test(id)) return "episodes";
      if (/^podcasts-(older|recent|indexed)/.test(id)) return "shows";
      return "podcast-notices";
    case "recommend":
      return /^recommend-(club|catalog|short|single)/.test(id) ? "recommend" : "library-picks";
    case "help":
      return id.endsWith("-plain") ? "help-text" : "help";
    case "nominate":
    case "nominations":
    case "withdraw":
      return "nominations";
    case "vote":
    case "pick":
      return command;
    case "picks":
    case "clearclub":
      return "history";
    case "series":
    case "announcement":
      return command;
    case "notice":
      return id.startsWith("club-") ? "club-notices" : "notices";
    default:
      return "accounts";
  }
}

/** Only local, inert assets. The headline is a test label and is never part of the reply. */
function article(example: Reply) {
  const { id, command, payload, radar } = example;
  if (!/^[a-z0-9-]+$/.test(id) || !/^[a-z0-9-]+$/.test(command))
    throw new Error("Bad gallery label");
  const label =
    command === "notice" || command === "announcement" ? id : "/" + command + " · " + id;
  const visibility = command === "notice" ? "" : example.private ? "Private" : "Channel";
  return `<article class="discord" data-example="${id}">
    <h2>${label} <span>${visibility}</span></h2>
    <div class="chat"><img width="36" height="36" alt="" src="data:image/png;base64,${mark}">
    <div class="message"><header>Bookclerk <span>APP</span> <time>10:37 AM</time></header>
    ${renderReply(payload, radar)}</div></div>
  </article>`;
}

const screens = new Map<string, Reply[]>();
for (const reply of samples) {
  const key = group(reply);
  if (!screens.has(key)) screens.set(key, []);
  screens.get(key)!.push(reply);
}
test("rejects unknown controls and escapes sample text", () => {
  expect(() => renderReply({ components: [{ type: 999 }] })).toThrow(/Unsupported Discord/);
  expect(() => renderReply({ components: [], future_field: true })).toThrow(/Unsupported Discord/);
  const html = renderReply({ content: '**<img src="https://example.org/pic">**' });
  expect(html).toContain("&lt;img");
  expect(html).not.toContain("<img");
});

test("every reply has one gallery entry", () => {
  expect(screens.size).toBeGreaterThan(0);
  const ids = Array.from(screens.values())
    .flat()
    .map((s) => s.id);
  expect(new Set(ids).size).toBe(samples.length);
});

for (const [name, rows] of screens) {
  for (const theme of ["light", "dark"] as const) {
    test(`Discord ${name} (${theme})`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: theme });
      const outgoing: string[] = [];
      await page.route("**/*", (route) => {
        outgoing.push(route.request().url());
        return route.abort();
      });
      await page.setContent(`<!doctype html><html lang="en"><head>
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <title>Bookclerk · Discord replies</title><style>${css}
        body { margin:0; font:16px/1.4 system-ui,sans-serif; background:#f2f3f5 }
        @media(prefers-color-scheme:dark){body{background:#121215}}
        main { max-width:740px; margin:auto }
        article { background:var(--dc-bg); color:var(--dc-fg); padding:16px; margin-bottom:10px }
        h2 { margin:0 0 10px; font:600 13px/1.4 system-ui,sans-serif; color:var(--dc-muted);overflow-wrap:anywhere }
        h2 span { float:right; font-weight:400 }
        .chat { display:flex; gap:12px }
        .message { flex:1; min-width:0 }
        header { display:flex; align-items:center; gap:6px; font-weight:650; margin-bottom:5px }
        header span { font:600 10px/16px system-ui,sans-serif; padding:0 4px; background:var(--dc-primary);color:white;border-radius:4px }
        time { font-size:12px; font-weight:400; color:var(--dc-muted) }
        </style></head><body><main><h1 hidden>Discord replies</h1>${rows.map(article).join("")}</main></body></html>`);
      const bad = await page.evaluate(async () => {
        await document.fonts.ready;
        await Promise.all([...document.images].map((image) => image.decode()));
        return [...document.querySelectorAll<HTMLElement>("article")]
          .filter((card) => {
            const reply = card.querySelector<HTMLElement>(".dc-reply");
            return (
              !reply?.innerText.trim() ||
              [card, ...card.querySelectorAll<HTMLElement>("div,button,summary,li")].some(
                (node) => node.scrollWidth > node.clientWidth + 1,
              )
            );
          })
          .map((card) => card.dataset.example);
      });
      expect(outgoing).toEqual([]);
      expect(bad, "Empty or overflowing Discord responses").toEqual([]);
      await expect(page.locator(".dc-reply")).toHaveCount(rows.length);
      const result = await new AxeBuilder({ page })
        .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
        .analyze();
      expect(
        result.violations.map((v) => [v.id, v.nodes.slice(0, 2).map((n) => n.target)]),
      ).toEqual([]);
      await expect(page).toHaveScreenshot(`discord--${name}--${theme}.png`, { fullPage: true });
    });
  }
}
