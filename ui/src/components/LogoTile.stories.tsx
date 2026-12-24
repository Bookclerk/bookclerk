/** Stories for {@link LogoTile}: each kind of logo, drawn here rather than a store's own. */
import type { Meta, StoryObj } from "@storybook/react-vite";
import { LogoTile } from "./LogoTile";

/**
 * A drawn logo as an address.
 *
 * @param shapes - The SVG shapes, in a 128-unit square.
 */
function drawn(shapes: string): string {
  return `data:image/svg+xml,${encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128">${shapes}</svg>`,
  )}`;
}

const meta = {
  title: "Library/LogoTile",
  component: LogoTile,
  args: { sources: [], name: "Echo Books", className: "h-12 w-12" },
} satisfies Meta<typeof LogoTile>;

export default meta;

/** A story of {@link LogoTile}. */
type Story = StoryObj<typeof meta>;

/** A square logo fills the tile, with no frame. */
export const Square: Story = {
  args: {
    sources: [
      drawn(
        '<rect width="128" height="128" fill="#c84a34"/><circle cx="64" cy="64" r="30" fill="#fff"/>',
      ),
    ],
  },
};

/** A round logo sits on white with a little room. */
export const Round: Story = {
  args: { sources: [drawn('<circle cx="64" cy="64" r="64" fill="#3d7f7a"/>')] },
};

/** A mark on a clear background sits on white too. */
export const Clear: Story = {
  args: { sources: [drawn('<path d="M64 0 128 128H0z" fill="#0b3553"/>')] },
};

/** No logo: the first letters, in the house colours. */
export const Letters: Story = {};

/** No logo, but colours of its own. */
export const BrandLetters: Story = {
  args: { brand: { bg: "#2f5d50", fg: "#ffffff" } },
};
