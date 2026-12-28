import {
  Book,
  Headphones,
  LayoutGrid,
  LayoutPanelTop,
  Mic,
  Tablet,
  type LucideIcon,
} from "lucide-react";
import type { WorkFormat, WorkSummary } from "@/lib/api";
import { formatMarks, formatTab, marksInWords } from "@/lib/formats";
import { cn } from "@/lib/utils";

/** Each format's picture: the same one on its tab and under a title. */
const ICONS: Record<WorkFormat, LucideIcon> = {
  audiobook: Headphones,
  podcast: Mic,
  ebook: Tablet,
  comic: LayoutPanelTop,
  print: Book,
};

/**
 * A format's picture.
 *
 * @param props - The format, and classes for its size.
 */
export function FormatIcon({ format, className }: { format: WorkFormat; className?: string }) {
  const Icon = ICONS[format];
  return <Icon className={cn("h-4 w-4 shrink-0", className)} aria-hidden />;
}

/**
 * A page's tabs: everything, then one per format. They share the width of a
 * phone, each a picture over its name, so none is out of sight.
 *
 * @param props - The formats with a tab (none draws nothing), the one
 *   chosen (`null` for everything), and what chooses one.
 */
export function FormatTabs({
  formats,
  format,
  onFormat,
}: {
  formats: readonly WorkFormat[];
  format: WorkFormat | null;
  onFormat: (next: WorkFormat | null) => void;
}) {
  if (formats.length === 0) return null;
  return (
    <div
      role="group"
      aria-label="Format"
      className="-mx-3 flex border-b border-ink/10 px-1 sm:mx-0 sm:gap-1 sm:px-0"
    >
      {[null, ...formats].map((tab) => (
        <button
          key={tab ?? "all"}
          type="button"
          aria-pressed={format === tab}
          onClick={() => onFormat(tab)}
          className={cn(
            "flex min-h-14 min-w-0 flex-1 flex-col items-center justify-center gap-1 border-b-3 px-0.5 pt-1.5 pb-1 text-xs transition-colors focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal sm:min-h-11 sm:flex-none sm:flex-row sm:gap-2 sm:px-3.5 sm:py-2 sm:text-base",
            format === tab
              ? "border-teal font-semibold text-ink"
              : "border-transparent text-ink/70 hover:text-ink",
          )}
        >
          {tab ? (
            <FormatIcon format={tab} className="h-5 w-5 sm:h-4.5 sm:w-4.5" />
          ) : (
            <LayoutGrid className="h-5 w-5 shrink-0 sm:h-4.5 sm:w-4.5" aria-hidden />
          )}
          <span className="max-w-full truncate">{tab ? formatTab(tab) : "All"}</span>
        </button>
      ))}
    </div>
  );
}

/**
 * The formats a title exists in, a picture each: filled when the library
 * has it, outlined when not. A screen reader hears them in words.
 *
 * @param props - The title's row, and classes for the line.
 */
export function FormatMarks({
  work,
  className,
}: {
  work: Pick<WorkSummary, "formats" | "held_formats">;
  className?: string;
}) {
  const marks = formatMarks(work);
  if (marks.length === 0) return null;
  const words = marksInWords(marks);
  return (
    <span role="img" aria-label={words} title={words} className={cn("flex gap-1", className)}>
      {marks.map(({ format, held }) => (
        <span
          key={format}
          className={cn(
            "grid h-6 w-6.5 place-items-center rounded-md border",
            held ? "border-ink bg-ink text-paper" : "border-ink/30 text-ink/70",
          )}
        >
          <FormatIcon format={format} className="h-3.5 w-3.5" />
        </span>
      ))}
    </span>
  );
}
