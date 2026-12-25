/** Stories for {@link PlayNextButton}. */
import type { Meta, StoryObj } from "@storybook/react-vite";
import { PlayNextButton } from "@/components/PlayNextButton";

const meta = {
  title: "Player/PlayNextButton",
  component: PlayNextButton,
  args: { workId: "work-1", title: "The Long Way Round", onPlayNext: async () => {} },
} satisfies Meta<typeof PlayNextButton>;

export default meta;

/** A story of the button. */
type Story = StoryObj<typeof meta>;

/** Before it is pressed. */
export const Ready: Story = {};
