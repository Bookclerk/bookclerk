// The Discord Worker has no canvas. Draw a bounded RGB image in memory
// and upload it with this private answer. No chart service, cache or URL
// receives a reader's interests.
import type { RadarAxis } from "./frames.ts";
import { glyphs } from "./radar-font.ts";

/** A pixel position measured from the top left. */
type Point = readonly [number, number];
/** Two device pixels per CSS pixel on a typical phone. */
const WIDTH = 720,
  HEIGHT = 356;
/** Dark slate, muted grid, reader (dashed) and book (solid). */
const BACK = 0x1c202a,
  GRID = 0x444c5b,
  TASTE = 0xffad89,
  BOOK = 0x68e0d3,
  TEXT = 0xf1f3fa;
/** One advance byte followed by a 36 by 36 alpha mask. */
const STRIDE = 1297;

/** Inflate only the bundled font, never any data from a library. */
async function alphabet(): Promise<Uint8Array> {
  const raw = Uint8Array.from(atob(glyphs), (c) => c.charCodeAt(0));
  const body = new Blob([raw]).stream().pipeThrough(new DecompressionStream("deflate"));
  return new Uint8Array(await new Response(body).arrayBuffer());
}

/** Prefix a PNG data chunk with its size and type and append the PNG checksum. */
function chunk(type: string, data: Uint8Array): Uint8Array<ArrayBuffer> {
  const part = new Uint8Array(12 + data.length);
  const view = new DataView(part.buffer);
  view.setUint32(0, data.length);
  part.set(new TextEncoder().encode(type), 4);
  part.set(data, 8);
  let crc = 0xffffffff;
  for (const b of part.subarray(4, part.length - 4)) {
    crc ^= b;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  view.setUint32(8 + data.length, ~crc);
  return part;
}

/** Encode RGB rows with a zero filter byte and a single deflate stream. */
async function png(rows: Uint8Array<ArrayBuffer>): Promise<Blob> {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, WIDTH);
  view.setUint32(4, HEIGHT);
  header.set([8, 2], 8);
  const compressed = new Blob([rows]).stream().pipeThrough(new CompressionStream("deflate"));
  const pixels = new Uint8Array(await new Response(compressed).arrayBuffer());
  return new Blob(
    [
      new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]),
      chunk("IHDR", header),
      chunk("IDAT", pixels),
      chunk("IEND", new Uint8Array()),
    ],
    { type: "image/png" },
  );
}

/**
 * Draw the same two normalized shapes as Bookclerk's TasteRadar. Short
 * profiles have too few vertices for a polygon, so use paired bars.
 *
 * @param axes - One to six validated spokes in the library's display order.
 * @returns A transient image, with numbered labels for the same axes.
 */
export async function radarImage(axes: readonly RadarAxis[]): Promise<Blob> {
  if (!axes.length || axes.length > 6) throw Error("Invalid radar size");
  const font = await alphabet();
  const rows = new Uint8Array((WIDTH * 3 + 1) * HEIGHT);
  /** Alpha-composite a pixel without writing into another row. */
  function pixel(x: number, y: number, color: number, alpha = 1) {
    if (x < 0 || y < 0 || x >= WIDTH || y >= HEIGHT) return;
    const i = y * (WIDTH * 3 + 1) + 1 + x * 3;
    for (let channel = 0; channel < 3; channel++) {
      const value = (color >>> (16 - channel * 8)) & 255;
      rows[i + channel] = Math.round(alpha * value + (1 - alpha) * rows[i + channel]!);
    }
  }
  for (let y = 0; y < HEIGHT; y++) for (let x = 0; x < WIDTH; x++) pixel(x, y, BACK);
  /** Soft disc used for markers and stroke ends. */
  function circle([x, y]: Point, r: number, color: number) {
    for (let j = Math.floor(y - r); j <= Math.ceil(y + r); j++)
      for (let i = Math.floor(x - r); i <= Math.ceil(x + r); i++) {
        const a = r + 0.5 - Math.hypot(i - x, j - y);
        if (a > 0) pixel(i, j, color, Math.min(1, a));
      }
  }
  /** Stamp discs along a segment, alternating dashes for the reader. */
  function line([x, y]: Point, [u, v]: Point, color: number, width: number, dashed = false) {
    const n = Math.max(1, Math.ceil(Math.hypot(u - x, v - y)));
    for (let j = 0; j <= n; j++)
      if (!dashed || j % 17 < 9)
        circle([x + ((u - x) * j) / n, y + ((v - y) * j) / n], width / 2, color);
  }
  /** Label in the local UI font. Keep the full Unicode label in the accessible description. */
  function label(value: string, x: number, y: number, color = TEXT) {
    let caption = value;
    const measure = (s: string) =>
      Array.from(s).reduce((sum, c) => sum + (font[(c.charCodeAt(0) - 32) * STRIDE] ?? 0), 0);
    if (x + measure(value) > WIDTH - 14) {
      while (caption.length && x + measure(caption + "...") > WIDTH - 14)
        caption = caption.slice(0, -1);
      caption = caption.trimEnd() + "...";
    }
    for (const ch of caption) {
      const code = ch.charCodeAt(0);
      const index = (code - 32) * STRIDE;
      const advance = font[index] ?? 0;
      if (x + advance > WIDTH - 14) break;
      for (let j = 0; j < 36; j++)
        for (let i = 0; i < 36; i++) {
          const a = font[index + 1 + j * 36 + i];
          if (a) pixel(x + i - 2, y + j - 19, color, a / 255);
        }
      x += advance;
    }
  }
  /** Shared spoke numbers associate the legend with the graph. */
  function badge(at: Point, i: number) {
    circle(at, 17, 0x374151);
    label(String(i + 1), Math.round(at[0]) - 7, Math.round(at[1]));
  }
  /** Fill a star-shaped profile using paired horizontal intersections. */
  function shape(points: Point[], color: number, opacity: number) {
    for (let y = 54; y < 304; y++) {
      const hits: number[] = [];
      points.forEach(([x, v], i) => {
        const [u, w] = points[(i + 1) % points.length]!;
        if (v > y !== w > y) hits.push(x + ((u - x) * (y - v)) / (w - v));
      });
      hits.sort((a, b) => a - b);
      for (let i = 1; i < hits.length; i += 2)
        for (let x = Math.ceil(hits[i - 1]!); x < hits[i]!; x++) pixel(x, y, color, opacity);
    }
  }
  /** Close a polygon, including its final edge. */
  function outline(points: Point[], color: number, width: number, dashed = false) {
    points.forEach((p, i) => line(p, points[(i + 1) % points.length]!, color, width, dashed));
  }
  const center: Point = [174, 178];
  /** Clockwise from noon as on the library page. */
  function point(i: number, r: number): Point {
    const a = (i * Math.PI * 2) / axes.length;
    return [center[0] + r * Math.sin(a), center[1] - r * Math.cos(a)];
  }
  if (axes.length >= 3) {
    const reader = axes.map((axis, i) => point(i, (122 * axis.share) / 1000));
    const book = axes.map((axis, i) => point(i, (122 * axis.bookShare) / 1000));
    for (const radius of [30.5, 61, 91.5, 122])
      outline(
        axes.map((_, i) => point(i, radius)),
        GRID,
        1.6,
      );
    axes.forEach((_, i) => line(center, point(i, 122), GRID, 1.6));
    shape(reader, TASTE, 0.19);
    shape(book, BOOK, 0.46);
    outline(reader, TASTE, 3, true);
    outline(book, BOOK, 3.5);
    book.forEach((p) => circle(p, 5, BOOK));
    axes.forEach((_, i) => badge(point(i, 151), i));
  } else {
    axes.forEach((axis, i) => {
      const y = 178 + (i - (axes.length - 1) / 2) * 105;
      badge([35, y], i);
      for (const [value, dy, color] of [
        [axis.share, -12, TASTE],
        [axis.bookShare, 12, BOOK],
      ] as const) {
        line([70, y + dy], [310, y + dy], GRID, 10);
        if (value) line([70, y + dy], [70 + (240 * value) / 1000, y + dy], color, 10);
      }
    });
  }
  line([355, 27], [355, 329], GRID, 1);
  line([383, 44], [419, 44], TASTE, 4, true);
  label("You", 430, 44, TASTE);
  line([511, 44], [548, 44], BOOK, 4);
  label("This book", 561, 44, BOOK);
  const dy = Math.min(58, 252 / axes.length);
  axes.forEach(({ name }, i) => {
    const y = Math.round(199 + (i - (axes.length - 1) / 2) * dy);
    badge([397, y], i);
    const display = name.replace(/[’‘]/gu, "'").replace(/[–—]/gu, "-");
    label(/^[\x20-\x7e\xa0-\xff]+$/u.test(display) ? display : "Interest " + String(i + 1), 429, y);
  });
  return png(rows);
}
