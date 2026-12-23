/** Stories for {@link AxisCard}: one part of a patron's taste on the My Taste page. */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { MyTasteAxis } from "@/lib/api";
import { AxisCard } from "./TastePage";

/** A part of a taste made of the viewer's own books. */
const fantasy: MyTasteAxis = {
  id: "ax_3f9c1d2e4a",
  name: "Fantasy",
  profile_name: "Fantasy",
  renamed: false,
  importance: "usual",
  importance_factor: 1,
  pull: 1,
  strength: 1,
  share: 1,
  confidence: 0.88,
  books: 14,
  provenance: "own",
  new: false,
  works: [
    { work_id: "w1", title: "The Name of the Wind", evidence: ["finished", "held", "rated"] },
    { work_id: "w2", title: "Mistborn", evidence: ["finished", "held"] },
    { work_id: "w3", title: "The Hundred Thousand Kingdoms", evidence: ["wished"] },
  ],
};

const meta = {
  title: "Discover/MyTaste",
  component: AxisCard,
  args: {
    axis: fantasy,
    busy: false,
    onRename: () => Promise.resolve(true),
    onImportance: () => {},
    onLeaveOut: () => {},
  },
  decorators: [
    (Story) => (
      <div className="max-w-2xl">
        <Story />
      </div>
    ),
  ],
} satisfies Meta<typeof AxisCard>;

export default meta;

/** A story of {@link AxisCard}. */
type Story = StoryObj<typeof meta>;

/** The strongest part, as the profile names it. */
export const Strongest: Story = {};

/** A part the patron renamed and asked to count for more. */
export const RenamedCountingMore: Story = {
  args: {
    axis: {
      ...fantasy,
      id: "ax_9a8b7c6d5e",
      name: "Cosy mysteries",
      profile_name: "Mystery",
      renamed: true,
      importance: "more",
      importance_factor: 1.5,
      pull: 1.1,
      strength: 0.46,
      share: 0.46,
      confidence: 0.94,
      books: 30,
    },
  },
};

/** A part that comes from the library's shelves while the patron has few books. */
export const FromTheLibrarysShelves: Story = {
  args: {
    axis: {
      ...fantasy,
      id: "ax_1b2c3d4e5f",
      name: "World War II",
      profile_name: "World War II",
      strength: 0.32,
      share: 0.32,
      confidence: 0.5,
      books: 2,
      provenance: "library",
      works: [{ work_id: "w9", title: "Band of Brothers", evidence: ["household"] }],
    },
  },
};

/** An interest all of whose books are among the newest: marked new. */
export const NewInterest: Story = {
  args: {
    axis: {
      ...fantasy,
      id: "ax_2c3d4e5f6a",
      name: "Cosy mysteries",
      profile_name: "Cosy mysteries",
      strength: 0.41,
      share: 0.41,
      confidence: 0.67,
      books: 4,
      new: true,
      works: [{ work_id: "w12", title: "The Thursday Murder Club", evidence: ["held"] }],
    },
  },
};
