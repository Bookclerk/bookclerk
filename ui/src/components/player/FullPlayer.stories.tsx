/**
 * Stories for {@link FullPlayer} and {@link FullSample}, which take the
 * whole screen, with each list, and for what opens over them.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { PlayerState } from "@/lib/player";
import type { PlayerList } from "@/lib/playerAddress";
import { NO_EXTRAS, type PlayerExtras } from "@/lib/playerExtras";
import { usePlayerLayout } from "@/lib/playerLayout";
import { DEFAULT_PLAYER_SETTINGS } from "@/lib/playerSettings";
import type { TimelineView } from "@/lib/playerTimeline";
import type { SampleState } from "@/lib/samplePlayer";
import { FullPlayer, FullSample } from "@/components/player/FullPlayer";
import { book, deep, extras, paused, playerIn, still } from "@/components/playerStoryState";

/**
 * The full player over `state`.
 *
 * @param props - What it shows; `list` opens one of the lists, over the
 *   controls on a phone; `sample` instead of the book when given.
 */
function Full({
  state,
  around,
  timeline,
  list,
  sample,
}: {
  state: PlayerState;
  around: PlayerExtras;
  timeline: TimelineView;
  list?: PlayerList;
  sample?: SampleState;
}) {
  const layout = usePlayerLayout();
  // Fixed content alone would leave the story's own box empty.
  return (
    <div className="h-dvh">
      {sample ? (
        <FullSample
          sample={{ seek: () => {}, skip: () => {}, toggle: () => {} }}
          state={sample}
          skipSeconds={30}
          layout={layout}
          onBook={() => {}}
          onClose={() => {}}
        />
      ) : (
        <FullPlayer
          player={playerIn(state)}
          state={state}
          settings={{ ...DEFAULT_PLAYER_SETTINGS, timeline }}
          extras={around}
          actions={still}
          layout={layout}
          view={{ list: list ?? "chapters", listOpen: list !== undefined }}
          onList={() => {}}
          onClose={() => {}}
        />
      )}
    </div>
  );
}

const meta = {
  title: "Player/FullPlayer",
  component: Full,
  args: { state: deep, around: extras, timeline: "chapter" },
  parameters: { layout: "fullscreen" },
} satisfies Meta<typeof Full>;

export default meta;

/** A story of the full player. */
type Story = StoryObj<typeof meta>;

/** Playing, the timeline showing the chapter, with a way back from a jump. */
export const Chapter: Story = {};

/** The whole book on the timeline, and what is up next. */
export const UpNext: Story = { args: { timeline: "book", list: "up-next" } };

/** Where the other patrons are. */
export const Patrons: Story = { args: { list: "patrons" } };

/** The bookmarks and their notes. */
export const Bookmarks: Story = { args: { list: "bookmarks" } };

/** The places left in this visit and in earlier ones. */
export const History: Story = { args: { list: "history" } };

/** A listener who hides their place sees nobody else's. */
export const Hidden: Story = {
  args: {
    list: "patrons",
    around: {
      ...extras,
      patrons: {
        enabled: true,
        sharing: false,
        chapters: null,
        you: null,
        safe_chapters: null,
        patrons: [],
      },
    },
  },
};

/** A book without chapters, finished, in a language that starts over. */
export const Finished: Story = {
  args: {
    around: NO_EXTRAS,
    state: {
      ...paused,
      positionMs: paused.durationMs ?? 0,
      finished: true,
      language: "es",
      languages: ["en", "es"],
      movedFrom: "en",
    },
  },
};

/** Captions on, in a book that has them: the lines being said. */
export const WithCaptions: Story = {
  args: {
    state: {
      ...deep,
      captioned: true,
      captionsOn: true,
      caption: ["It is a truth universally acknowledged,", "that a single man in possession"],
    },
  },
};

/** A sample of a book the library lacks: its best price and the wishlist. */
export const Sample: Story = {
  args: {
    sample: {
      status: "playing",
      target: {
        key: "story",
        title: book.title,
        authors: book.authors,
        narrators: "Tess Marlow",
        book: { work: "story" },
        coverPath: null,
        offer: {
          price: { label: "$12.99", url: "https://store.example/book" },
          wished: false,
          wish: async () => {},
        },
        sample: { url: "/api/samples/story", kind: "store" },
      },
      positionMs: 60_000,
      durationMs: 5 * 60_000,
      error: null,
    },
  },
};
