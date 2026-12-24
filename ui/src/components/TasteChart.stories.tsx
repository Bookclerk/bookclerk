/** Stories for {@link TasteChart}: a patron's taste drawn as one picture on My Taste. */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { MyTaste, MyTasteAxis } from "@/lib/api";
import { TasteChart } from "./TasteChart";

/**
 * An interest of the story's taste.
 *
 * @param id - Its id.
 * @param name - What it is called.
 * @param books - How many books it holds.
 * @returns The interest, with no works listed.
 */
function axis(id: string, name: string, books: number): MyTasteAxis {
  return {
    id,
    name,
    profile_name: name,
    renamed: false,
    importance: "usual",
    importance_factor: 1,
    pull: 1,
    strength: 0.8,
    share: 0.8,
    confidence: 0.8,
    books,
    provenance: "own",
    new: false,
    works: [],
  };
}

/** A taste of nine interests in four broad groups. */
const taste: MyTaste = {
  state: "ready",
  profile_revision: "9f2c4e6a8b0d1f35",
  built_at: "2026-12-09T12:00:00Z",
  up_to_date: true,
  library_prior: "on",
  uses_library: false,
  axes: [
    axis("ax_dragons", "Dragons", 14),
    axis("ax_fae", "Fae courts", 6),
    axis("ax_heists", "Fantasy heists", 4),
    axis("ax_cosy", "Cosy mysteries", 9),
    axis("ax_noir", "Noir", 5),
    axis("ax_police", "Police procedurals", 3),
    axis("ax_space", "Space opera", 11),
    axis("ax_first", "First contact", 4),
    axis("ax_memoir", "Memoirs", 3),
  ],
  groups: [
    { id: "gr_fantasy", name: "Fantasy", axes: ["ax_dragons", "ax_fae", "ax_heists"], share: 1 },
    { id: "gr_space", name: "Science fiction", axes: ["ax_space", "ax_first"], share: 0.8 },
    { id: "gr_crime", name: "Crime", axes: ["ax_cosy", "ax_noir", "ax_police"], share: 0.85 },
    { id: "gr_memoir", name: "Memoirs", axes: ["ax_memoir"], share: 0.35 },
  ],
  unplaced: 0,
  excluded: [],
};

const meta = {
  title: "Discover/MyTasteChart",
  component: TasteChart,
  args: { taste, chart: "treemap", onChart: () => {} },
  decorators: [
    (Story) => (
      <div className="max-w-xl">
        <Story />
      </div>
    ),
  ],
} satisfies Meta<typeof TasteChart>;

export default meta;

/** A story of {@link TasteChart}. */
type Story = StoryObj<typeof meta>;

/** Nested rectangles, the default. */
export const Treemap: Story = {};

/** Rings: the groups inside, their interests outside. */
export const Sunburst: Story = { args: { chart: "sunburst" } };

/** Circles packed inside circles. */
export const Bubbles: Story = { args: { chart: "bubbles" } };
