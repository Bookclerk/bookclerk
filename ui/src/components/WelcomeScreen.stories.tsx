/**
 * Stories for {@link WelcomeScreen} as the desktop window opens it. The app
 * pages the visual suite opens in a browser only show what a server asks.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import { WelcomeScreen } from "./WelcomeScreen";

const meta = {
  title: "Setup/WelcomeScreen",
  component: WelcomeScreen,
  // The frame fills the screen as the first run does.
  parameters: { layout: "fullscreen" },
  args: { desktop: true, onStartNew: () => {}, onJoined: () => {} },
} satisfies Meta<typeof WelcomeScreen>;

export default meta;

/** A story of the welcome screen. */
type Story = StoryObj<typeof meta>;

/** A fresh desktop install asks whether this computer is a clerk or a branch. */
export const ClerkOrBranch: Story = {};
