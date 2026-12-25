/**
 * Stories for {@link TasteRadarChart}: six, four and three axes, each with
 * the book's share in teal, the taste's in brick and their overlap deeper.
 */
import type { Meta, StoryObj } from "@storybook/react-vite";
import type { TasteAxisProvenance, TasteRadarAxis } from "@/lib/api";
import { TasteAxisRows, TasteRadarChart } from "./TasteRadar";

/**
 * An axis named `name` with `score`, made by `books` books and wishes: the
 * viewer's own unless `provenance` says the library's. Its strength grows
 * with its books unless `strength` is given. A score of 0 has the
 * position `below` (where the book sits before clamping), else the score.
 */
function axis(
  name: string,
  score: number,
  books: number,
  examples: string[],
  provenance: TasteAxisProvenance = "own",
  strength: number = Math.min(1, Math.sqrt(books / 14)),
  below: number = -0.4,
): TasteRadarAxis {
  return {
    id: `ax_${name}`,
    interest: `ax_${name}`,
    interest_name: name,
    interests: 1,
    name,
    score: Math.max(score, 0),
    position: score > 0 ? score : below,
    importance_factor: 1,
    contribution: score * (0.5 + 0.5 * strength),
    strength,
    share: strength,
    book_share: Math.max(score, 0) * 1.2,
    picked: "taste",
    confidence: books / (books + 2),
    books,
    provenance,
    examples: examples.map((title, i) => ({
      work_id: `${name}-${i}`,
      title,
      held: provenance !== "library",
      evidence: provenance === "library" ? ["household"] : ["held"],
    })),
  };
}

const meta = {
  title: "Discover/TasteRadar",
  component: TasteRadarChart,
  args: {
    axes: [
      axis("Fantasy", 0.86, 14, ["The Name of the Wind", "Mistborn", "A Wizard of Earthsea"]),
      axis("Science Fiction", 0.58, 9, ["Dune", "Project Hail Mary", "The Left Hand of Darkness"]),
      axis("Discworld", 0.31, 4, ["Good Omens", "Guards! Guards!"]),
      axis("Mystery", 0.12, 6, ["The Thursday Murder Club", "Gaudy Night", "The Big Sleep"]),
      axis("Like SPQR", 0.05, 5, ["SPQR", "The Guns of August", "1491"]),
      axis("New York Times bestseller", 0.22, 3, ["Born a Crime", "Educated"]),
    ],
  },
  decorators: [
    (Story) => (
      <div className="@container max-w-xl">
        <Story />
      </div>
    ),
  ],
} satisfies Meta<typeof TasteRadarChart>;

export default meta;

/** A story of {@link TasteRadarChart}. */
type Story = StoryObj<typeof meta>;

/** Six axes, the most a radar has; the tile shows the closest one. */
export const SixAxes: Story = {};

/** Four axes. */
export const FourAxes: Story = {
  args: { axes: meta.args.axes.slice(0, 4) },
};

/** Three axes, the fewest that make a radar, with a book far from all. */
export const ThreeAxesFarFromAll: Story = {
  args: {
    axes: [
      axis("Cooking", 0.08, 3, ["Salt, Fat, Acid, Heat", "Bread at Home"]),
      axis("Travel", 0.0, 2, ["In Patagonia"]),
      axis("Poetry", 0.15, 2, []),
    ],
  },
};

/**
 * Three axes, with a book that fits one in full and the others not at
 * all: its positions still lean towards the nearer of the two.
 */
export const ThreeAxesFitsOne: Story = {
  args: {
    axes: [
      axis("Science Fiction & Fantasy", 0.92, 11, ["Ender's Game", "Dune", "Hyperion"]),
      axis("Like Atomic Habits", 0, 4, ["Atomic Habits", "Deep Work"], "own", undefined, -0.9),
      axis(
        "Like And Then There Were None",
        0,
        3,
        ["And Then There Were None"],
        "own",
        undefined,
        -0.35,
      ),
    ],
  },
};

/** Two axes, too few for a radar: a row for each, the second made of the library's books. */
export const TwoAxesAsRows: Story = {
  render: () => (
    <TasteAxisRows
      axes={[
        axis("Epic fantasy", 0.82, 5, ["The Way of Kings", "Mistborn"]),
        axis("World War II", 0.1, 4, ["Band of Brothers"], "library"),
      ]}
    />
  ),
};
