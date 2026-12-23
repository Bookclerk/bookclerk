import type { Meta, StoryObj } from "@storybook/react-vite";
import { TasteMatch } from "@/components/TasteMatch";

const meta = {
  title: "Taste/TasteMatch",
  component: TasteMatch,
} satisfies Meta<typeof TasteMatch>;

export default meta;
type Story = StoryObj<typeof meta>;

/** Every form of the mark, at the sizes of the text it sits in. */
export const Forms: Story = {
  args: { match: 83 },
  render: () => (
    <div className="flex flex-col items-start gap-3 p-4 text-ink">
      <p className="text-sm">
        9 h 40 min <TasteMatch match={83} className="ml-2" />
      </p>
      <p className="text-base">
        <TasteMatch match={12} />
      </p>
      <p className="text-lg">
        <TasteMatch match={96} words />
      </p>
      <p className="text-base">
        <TasteMatch match={71} words of="books" />
      </p>
      <p className="text-base">
        <TasteMatch match={64} words onOpen={() => {}} />
      </p>
      <p className="rounded-md bg-[#0f1f2e] p-3 text-base">
        <TasteMatch match={88} words onDark />
      </p>
    </div>
  ),
};
