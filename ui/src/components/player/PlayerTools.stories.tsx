/**
 * Stories for what opens over the players: the speed, the sleep timer, a
 * new bookmark and the menus.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { ReactNode } from "react";
import type { PlayerState } from "@/lib/player";
import { DEFAULT_PLAYER_SETTINGS } from "@/lib/playerSettings";
import {
  BookmarkTool,
  MoreMenu,
  SleepTool,
  SpeedTool,
  ToolsMenu,
} from "@/components/player/PlayerTools";
import { deep, extras, playerIn, still } from "@/components/playerStoryState";

/**
 * A panel's frame around one of the tools.
 *
 * @param props - The tool.
 */
function Panel({ children }: { children: ReactNode }) {
  return (
    <div className="flex w-86 flex-col gap-3.5 rounded-2xl bg-player-panel p-4.5 text-player-text">
      {children}
    </div>
  );
}

const meta = {
  title: "Player/PlayerTools",
  component: Panel,
  args: { children: null },
} satisfies Meta<typeof Panel>;

export default meta;

/** A story of one tool. */
type Story = StoryObj<typeof meta>;

/** The player in a state. */
const of = (state: PlayerState) => ({ player: playerIn(state), state });

/** One and a half times the reader's pace. */
export const Speed: Story = {
  args: { children: <SpeedTool {...of({ ...deep, speed: 1.5 })} /> },
};

/** No timer runs yet. */
export const SleepTimer: Story = {
  args: { children: <SleepTool {...of(deep)} onClose={() => {}} /> },
};

/** Stopping after three chapters. */
export const SleepAfterChapters: Story = {
  args: { children: <SleepTool {...of({ ...deep, sleepChapter: 6 })} onClose={() => {}} /> },
};

/** Stopping in twelve minutes. */
export const SleepInMinutes: Story = {
  args: { children: <SleepTool {...of({ ...deep, sleepAt: 12 * 60_000 })} onClose={() => {}} /> },
};

/** A bookmark at the place the button was pressed. */
export const NewBookmark: Story = {
  args: { children: <BookmarkTool {...of(deep)} at={deep.positionMs} onDone={() => {}} /> },
};

/** The small player's tools where its row has no room for them. */
export const Tools: Story = {
  args: { children: <ToolsMenu speed={1.2} sleepLeft="12:00" patrons={3} onPick={() => {}} /> },
};

/** The full player's menu for a book with two languages and captions. */
export const More: Story = {
  args: {
    children: (
      <MoreMenu
        {...of({
          ...deep,
          language: "en",
          languages: ["en", "fr"],
          captioned: true,
          captionsOn: true,
        })}
        settings={DEFAULT_PLAYER_SETTINGS}
        extras={extras}
        actions={still}
        onList={() => {}}
        onClose={() => {}}
        onFailed={() => {}}
      />
    ),
  },
};
