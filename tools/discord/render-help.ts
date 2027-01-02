// Short, independently navigable help cards. No account state appears here,
// even in direct messages where the full history can outlive a link.

import { COLOR, EPHEMERAL, message, type Embed, type Message } from "./render-parts.ts";

/** Display order and stable command-independent identifiers for the menu. */
const TOPICS = [
  { value: "books", label: "Search & suggestions", emoji: { name: "🧭" } },
  { value: "podcasts", label: "Find shows & episodes", emoji: { name: "🎧" } },
  {
    value: "account",
    label: "Link your library",
    description: "Personal picks, taste & privacy",
    emoji: { name: "📚" },
  },
  { value: "club", label: "Choose a book together", emoji: { name: "💬" } },
  { value: "server", label: "Set up a server", emoji: { name: "⚙️" } },
] as const;

/** Topics understood by the help select. */
export type HelpTopic = (typeof TOPICS)[number]["value"];

/** Static copy used both in the rich card and its plain fallback. */
const HELP: Readonly<Record<HelpTopic, Required<Pick<Embed, "title" | "description" | "fields">>>> =
  {
    books: {
      title: "Books & podcasts",
      description:
        "Lookups are public by default. The channel sees your query and results. Add `private:true` for a reply only you can see.",
      fields: [
        {
          name: "Find a specific book",
          value:
            "`/book` shares one match from your linked library or the global catalog. Use `scope:global` to go straight to the catalog. **Check pricing** always opens privately.",
        },
        {
          name: "Find a podcast",
          value:
            "Use `/podcasts` for shows and episodes. Servers see the search and results. Details open privately.",
        },
        {
          name: "Get ideas for the club",
          value:
            "Try `/recommend` with a title, author or idea like **funny sci-fi**. Use `/series` with a series name or book title. Both search the global catalog by default. Details open privately.",
        },
        {
          name: "Have a Bookclerk library?",
          value:
            "Use `/link`, then add `scope:library` to search your library with `/book`, `/series` or `/recommend`. Leave the query blank on `/recommend` to share your library picks.",
        },
      ],
    },
    podcasts: {
      title: "Podcasts",
      description:
        "`/podcasts` shares your search and results unless you set `private:true`. Only you see the details you open.",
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
          value:
            "`/libraries` lists your links. Set one with `/default`. Use `/book private:true` for a private lookup or `/recommend private:true` for your own picks.",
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
        "Try `/recommend` with any catalog query. Suggestions are shared unless you set `private:true`. Book details open privately.",
      fields: [
        {
          name: "Make a shortlist",
          value:
            "`/nominate` and `/withdraw` announce changes in this channel. Post the shortlist with `/nominations`.",
        },
        {
          name: "Pick a winner",
          value:
            "Use `/vote` to start a poll and `/pick` to announce the winner. Post past choices with `/picks`.",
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
            "Use Discord’s command permissions to choose who can run setup and voting commands. Run `/pair` in the channel for new books. The bot needs View Channel, Send Messages and Embed Links. Attach Files is optional for global catalog covers.",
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
    ...(cards
      ? {
          flags: EPHEMERAL,
          embeds: [
            {
              ...page,
              color: COLOR,
              thumbnail: { url: "https://bookclerk.app/favicon-96x96.png" },
            },
          ],
        }
      : { embeds: [] }),
    components: [
      {
        type: 1,
        components: [
          { type: 2, style: 1, label: "Book", custom_id: "form:book" },
          { type: 2, style: 2, label: "Series", custom_id: "form:series" },
          { type: 2, style: 2, label: "Podcasts", custom_id: "form:podcasts" },
          topic === "account"
            ? { type: 2, style: 1, label: "My private picks", custom_id: "personal" }
            : { type: 2, style: 2, label: "Recommend", custom_id: "form:recommend" },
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
            options: TOPICS,
          },
        ],
      },
    ],
  };
}
