// Short, independently navigable help cards. No account state appears here,
// even in direct messages where the full history can outlive a link.

import { COLOR, EPHEMERAL, message, type Embed, type Message } from "./render-parts.ts";

/** Topics understood by the help select. */
export type HelpTopic = "books" | "podcasts" | "account" | "club" | "server";

/** Display order and stable command-independent identifiers for the menu. */
const TOPICS: readonly HelpTopic[] = ["books", "podcasts", "account", "club", "server"];

/** Static copy used both in the rich card and its plain fallback. */
const HELP: Readonly<Record<HelpTopic, Required<Pick<Embed, "title" | "description" | "fields">>>> =
  {
    books: {
      title: "Books & podcasts",
      description: "Search with or without a Bookclerk library.",
      fields: [
        {
          name: "Find a book",
          value:
            "Use `/search` for a title, author, series or ISBN. Results are private. Linked a library? Choose `scope:global` to search beyond it.",
        },
        {
          name: "Find a podcast",
          value: "Use `/podcasts` for shows or episodes.",
        },
        {
          name: "Get a recommendation",
          value:
            "Try `/recommend` with **funny sci-fi**. In a club, everyone sees the theme and suggestions. Leave the theme blank for private picks from your linked library.",
        },
      ],
    },
    podcasts: {
      title: "Podcasts",
      description: "Search podcasts separately from books with `/podcasts`.",
      fields: [
        {
          name: "Shows",
          value: "Look for a show by name, then select it to see its details and episodes.",
        },
        {
          name: "Episodes",
          value: "Try a topic such as **Mars** to find individual episodes across shows.",
        },
      ],
    },
    account: {
      title: "Your library & privacy",
      description:
        "In Bookclerk, open **Connected services** and choose **Link Discord**. Use the code with `/link`.",
      fields: [
        {
          name: "Choose a library",
          value: "`/libraries` lists your links. Set one with `/default`.",
        },
        {
          name: "Control your taste",
          value: "Use `/taste` to choose whether your preferences help a club pick books.",
        },
        {
          name: "Disconnect",
          value: "`/unlink` ends a link. `/forget` deletes everything the bot keeps about you.",
        },
      ],
    },
    club: {
      title: "Choose a book together",
      description:
        "In a server with Bookclerk, try `/recommend` with a theme. Everyone in the channel sees those suggestions. Book details open privately.",
      fields: [
        {
          name: "Make a shortlist",
          value:
            "Use `/nominate` to suggest a book, `/nominations` to see the list and `/withdraw` to remove your suggestion.",
        },
        {
          name: "Pick a winner",
          value:
            "A manager starts a poll with `/vote` and announces the winner with `/pick`. Look back with `/picks`.",
        },
      ],
    },
    server: {
      title: "Server setup",
      description: "`/addbot` adds Bookclerk to a server you manage or to your Discord account.",
      fields: [
        {
          name: "Share new arrivals",
          value:
            "With Manage Server, run `/pair` in the channel for new books. The bot needs View Channel, Send Messages and Embed Links. Attach Files is optional for global catalog covers.",
        },
        { name: "Stop new arrivals", value: "Run `/unpair` to disconnect the server." },
        {
          name: "Clear club history",
          value:
            "Use `/clearclub` only if you want to delete the server’s nominations, poll and past picks.",
        },
      ],
    },
  };

/**
 * Builds a private help page with the same controls in either display mode.
 *
 * @param topic - Selected section of help.
 * @param cards - Whether the bot may embed links in the channel.
 * @returns A fresh private reply. An update retains its original visibility.
 */
export function helpMessage(topic: HelpTopic = "books", cards = true): Message {
  const page = HELP[topic];
  const fallback = [
    `**${page.title}**`,
    page.description,
    ...page.fields.map(({ name, value }) => `**${name}**\n${value}`),
  ].join("\n\n");
  return {
    ...message(cards ? "" : fallback, EPHEMERAL),
    ...(cards ? { flags: EPHEMERAL, embeds: [{ ...page, color: COLOR }] } : { embeds: [] }),
    components: [
      {
        type: 1,
        components: [
          { type: 2, style: 1, label: "Books", custom_id: "form:search" },
          { type: 2, style: 2, label: "Podcasts", custom_id: "form:podcasts" },
          { type: 2, style: 2, label: "Recommend", custom_id: "form:recommend" },
        ],
      },
      {
        type: 1,
        components: [
          {
            type: 3,
            custom_id: "help",
            placeholder: "Browse help topics",
            min_values: 1,
            max_values: 1,
            options: TOPICS.map((value) => ({ label: HELP[value].title, value })),
          },
        ],
      },
    ],
  };
}
