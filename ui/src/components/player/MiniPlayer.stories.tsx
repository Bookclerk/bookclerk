/**
 * Stories for {@link MiniPlayer} and {@link MiniSample}, the small player
 * along the bottom of the app, in each state that looks different.
 *
 * It fills the story's width as it fills the app's, so the `desktop`
 * screenshot shows every tool and the `phone` one play and stop only.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { PlayerState } from "@/lib/player";
import { NO_EXTRAS, type PlayerExtras } from "@/lib/playerExtras";
import { usePlayerLayout } from "@/lib/playerLayout";
import { DEFAULT_PLAYER_SETTINGS } from "@/lib/playerSettings";
import type { TimelineView } from "@/lib/playerTimeline";
import type { SampleState } from "@/lib/samplePlayer";
import { MiniPlayer, MiniSample } from "@/components/player/MiniPlayer";
import { book, deep, extras, paused, playerIn, still } from "@/components/playerStoryState";

/**
 * The small player over `state`, with room above it for the bookmarks'
 * flags.
 *
 * @param props - What it shows; `sample` instead of the book when given.
 */
function Mini({
  state,
  around,
  timeline,
  sample,
}: {
  state: PlayerState;
  around: PlayerExtras;
  timeline: TimelineView;
  sample?: SampleState;
}) {
  const layout = usePlayerLayout();
  return (
    <div className="pt-6">
      {sample ? (
        <MiniSample
          sample={{ seek: () => {}, skip: () => {}, toggle: () => {}, stop: () => {} }}
          state={sample}
          skipSeconds={30}
          layout={layout}
          onOpen={() => {}}
          onBook={() => {}}
        />
      ) : (
        <MiniPlayer
          player={playerIn(state)}
          state={state}
          settings={{ ...DEFAULT_PLAYER_SETTINGS, timeline }}
          extras={around}
          actions={still}
          layout={layout}
          onOpen={() => {}}
        />
      )}
    </div>
  );
}

const meta = {
  title: "Player/MiniPlayer",
  component: Mini,
  args: { state: deep, around: extras, timeline: "chapter" },
} satisfies Meta<typeof Mini>;

export default meta;

/** A story of the small player. */
type Story = StoryObj<typeof meta>;

/** Playing, the timeline showing the chapter. */
export const Chapter: Story = {};

/** The whole book: a bar at each chapter, every bookmark, everyone's face. */
export const WholeBook: Story = { args: { timeline: "book" } };

/** A book without chapters, paused, with nobody else in it. */
export const Paused: Story = { args: { state: paused, around: NO_EXTRAS } };

/** Waiting for the stream, the length not yet known. */
export const Loading: Story = {
  args: {
    state: { ...paused, status: "loading", positionMs: 0, durationMs: null },
    around: NO_EXTRAS,
  },
};

/** Faster than normal, with a sleep timer twelve minutes from pausing. */
export const FastWithSleepTimer: Story = {
  args: { state: { ...deep, speed: 1.5, sleepAt: 12 * 60_000 } },
};

/** A stream that failed: a line across the top says so. */
export const Failed: Story = {
  args: { state: { ...paused, error: "The book could not be streamed." }, around: NO_EXTRAS },
};

/** A sample: no tools, and no price here. */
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
        sample: { url: "/api/samples/story", kind: "store" },
      },
      positionMs: 60_000,
      durationMs: 5 * 60_000,
      error: null,
    },
  },
};
