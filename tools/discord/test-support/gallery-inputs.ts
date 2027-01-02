// Exercise the actual handlers. No HTTP, account, database, token or interaction is required.
import assert from "node:assert/strict";
import { RESPONSE, type Context } from "../answers.ts";
import { onButton } from "../bot.ts";
import { onSuggest } from "../club.ts";
import type { Origin } from "../interactions.ts";
import type { MenuComponent } from "../render-parts.ts";

/** Server and user exist only for the permission branch of the handlers. */
const ORIGIN: Origin = {
  application: "1",
  token: "",
  direct: false,
  user: { id: "2", name: "Reader" },
  server: { guild: "3", channel: "4", installed: true, canPost: true, canPoll: true },
};

const titles = ["Red Rising", "Golden Son", "Morning Star"];
const books = titles.map((title, i) => ({
  id: "W" + String(i + 1).repeat(26),
  title,
  authors: ["Pierce Brown"],
}));
const limiter = { limit: async () => ({ success: true }) };

/** The handlers can only read the sample choices. An unexpected call fails the build. */
const context = {
  env: {
    LIMIT_CLUB: limiter,
    LIMIT_SUGGEST: limiter,
    CATALOG: { suggest: async () => ({ ok: true, value: books }) },
  },
  clubs: {
    countCall: async () => true,
    removable: async () =>
      books.map((book, i) => ({
        ...book,
        id: i + 1,
        work: book.id,
        authors: book.authors.join(", "),
      })),
  },
} as unknown as Context;

/** Modal and autocomplete payloads have no message wrapper. */
export async function inputSamples() {
  const result = [];
  for (const form of ["book", "series", "recommend", "podcasts"] as const) {
    const { type, data } = await onButton(context, ORIGIN, { name: "form", form });
    assert.ok(type === RESPONSE.modal && data && "title" in data);
    result.push({ id: form + "-prompt", command: form, private: true, payload: data });
  }
  const menu: MenuComponent = {
    type: 3,
    custom_id: "suits",
    placeholder: "Choose a book",
    min_values: 1,
    max_values: 1,
    options: books.map(({ id, title }) => ({
      label: title,
      value: id,
      description: "Pierce Brown",
    })),
  };
  const { type, data } = await onButton(
    context,
    ORIGIN,
    { name: "propose" },
    { layout: true, ephemeral: false, club: true, menu },
  );
  assert.ok(type === RESPONSE.modal && data && "title" in data);
  result.push({ id: "nominate-prompt", command: "nominate", private: true, payload: data });
  for (const name of ["nominate", "withdraw"] as const) {
    const answer = await onSuggest(context, ORIGIN, { name, text: "Pierce" });
    assert.ok(answer.type === RESPONSE.suggestions && answer.data && "choices" in answer.data);
    assert.equal(answer.data.choices.length, books.length);
    result.push({ id: name + "-suggestions", command: name, private: true, payload: answer.data });
  }
  return result;
}
