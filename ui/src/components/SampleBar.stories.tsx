/**
 * Stories for {@link SampleBarView}, the player bar while a title's sample
 * plays in it: the title marked as a sample, the transport buttons, the
 * clock and the cross, with no speed or sleep menus and no now-playing
 * view.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { SampleState } from "@/lib/samplePlayer";
import { SampleBarView } from "./PlayerBar";
import { book } from "./playerStoryState";

/** A sample engine stand-in that does nothing, for a fixed state. */
const still = { toggle: () => {}, skip: () => {}, seek: () => {}, stop: () => {} };

/** A store sample of the story book, a minute into five. */
const playing: SampleState = {
  status: "playing",
  target: {
    key: "story",
    title: book.title,
    authors: book.authors,
    coverPath: null,
    sample: { url: "/api/samples/story", kind: "store" },
  },
  positionMs: 60_000,
  durationMs: 5 * 60_000,
  error: null,
};

/**
 * The bar over `state`, as the app draws it.
 *
 * @param props - The state to show.
 */
function Bar({ state }: { state: SampleState }) {
  return <SampleBarView sample={still} state={state} />;
}

const meta = {
  title: "Player/SampleBar",
  component: Bar,
  args: { state: playing },
} satisfies Meta<typeof Bar>;

export default meta;

/** A story of the sample bar. */
type Story = StoryObj<typeof meta>;

/** Playing: the pause button shows, and "Sample" stands before the author. */
export const Playing: Story = {};

/** Still being cut: the length is unknown, so the timeline is disabled. */
export const StillCutting: Story = {
  args: { state: { ...playing, status: "loading", positionMs: 0, durationMs: null } },
};

/** No sample could be played: the error shows in a strip across the top of the bar. */
export const Failed: Story = {
  args: { state: { ...playing, status: "error", error: "The sample could not be played." } },
};
