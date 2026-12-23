/** Pixels along each side of the small copy of a logo that is measured. */
export const LOGO_SAMPLE_PX = 40;

/**
 * Room left around a logo with a clear background, as a share of the
 * tile's width.
 */
export const LOGO_ROOM = 0.1;

/** Lowest value of every channel that still reads as white; JPEG blurs it a little. */
const WHITE = 246;

/** Lowest alpha of a pixel that shows. */
const VISIBLE = 128;

/**
 * How a logo sits in its rounded square: the padding on every side as a
 * share of the tile's width, 0 for one that fills it to the edge.
 *
 * A logo that is a full square itself (or a square with rounded corners)
 * fills the tile, so no white frame shows around it. A round one, or one
 * with a clear background, sits on white and keeps {@link LOGO_ROOM} free;
 * margins it already has count towards that. A clear background arrives as
 * transparent pixels in an SVG or PNG and as white ones in the JPEG the
 * store icon route serves, so both count as empty.
 *
 * @param pixels - RGBA bytes of the logo drawn to a square of `size` pixels.
 * @param size - Pixels along each side.
 * @returns The padding, from 0 to {@link LOGO_ROOM}.
 */
export function logoPadding(pixels: ArrayLike<number>, size: number): number {
  const drawn = (x: number, y: number): boolean => {
    const at = (y * size + x) * 4;
    return (
      pixels[at + 3] >= VISIBLE &&
      (pixels[at] < WHITE || pixels[at + 1] < WHITE || pixels[at + 2] < WHITE)
    );
  };
  // Just inside each corner: past the rounding of a rounded square, and
  // still outside a circle.
  const near = Math.round((size - 1) * LOGO_ROOM);
  const far = size - 1 - near;
  if (drawn(near, near) && drawn(far, near) && drawn(near, far) && drawn(far, far)) return 0;

  let margin = size;
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      if (drawn(x, y)) margin = Math.min(margin, x, y, size - 1 - x, size - 1 - y);
    }
  }
  return Math.max(0, LOGO_ROOM - margin / size);
}

/**
 * Measures a loaded logo with {@link logoPadding}.
 *
 * @param image - The loaded image, served by Bookclerk itself.
 * @returns The padding; {@link LOGO_ROOM} for one that is not square or
 *   that the browser will not let the page read.
 */
export function measureLogo(image: HTMLImageElement): number {
  const { naturalWidth: width, naturalHeight: height } = image;
  if (width === 0 || Math.abs(width - height) > width * 0.05) return LOGO_ROOM;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = LOGO_SAMPLE_PX;
    canvas.height = LOGO_SAMPLE_PX;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return LOGO_ROOM;
    context.drawImage(image, 0, 0, LOGO_SAMPLE_PX, LOGO_SAMPLE_PX);
    const { data } = context.getImageData(0, 0, LOGO_SAMPLE_PX, LOGO_SAMPLE_PX);
    return logoPadding(data, LOGO_SAMPLE_PX);
  } catch {
    return LOGO_ROOM;
  }
}
