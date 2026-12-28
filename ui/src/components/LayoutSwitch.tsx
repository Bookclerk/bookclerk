import type { LucideIcon } from "lucide-react";
import { cn } from "@/lib/utils";

/** One layout a page can take. */
export interface LayoutOption<L extends string> {
  /** The layout. */
  value: L;
  /** Its name. */
  label: string;
  /** Its picture, which stands alone on a phone. */
  icon: LucideIcon;
}

/**
 * The switch between a page's layouts: joined buttons with the one in
 * force raised. A phone shows their icons alone. When `fitted`, the
 * `group/heading` around it says by `data-labels` whether the names fit (see
 * `useHeadingFit`).
 *
 * @param props - The layouts in order, the one shown (none lit until it is
 *   known), and what changes it.
 */
export function LayoutSwitch<L extends string>({
  options,
  layout,
  onLayout,
  fitted = false,
}: {
  options: readonly LayoutOption<L>[];
  layout: L | null;
  onLayout: (next: L) => void;
  fitted?: boolean;
}) {
  return (
    <div
      role="group"
      aria-label="Layout"
      className="flex shrink-0 gap-0.5 rounded-lg bg-ink/8 p-1 text-sm"
    >
      {options.map(({ value, label, icon: Icon }) => (
        <button
          key={value}
          type="button"
          aria-pressed={layout === value}
          onClick={() => onLayout(value)}
          title={label}
          className={cn(
            "flex items-center justify-center gap-2 rounded-md px-3 py-1.5 font-semibold transition-colors focus-visible:outline-2 focus-visible:outline-teal",
            layout === value ? "bg-card-strong text-ink shadow-sm" : "text-ink/75 hover:text-ink",
          )}
        >
          <Icon className="h-4 w-4" aria-hidden />
          <span
            className={cn(
              "sr-only",
              fitted ? "group-data-[labels=full]/heading:not-sr-only" : "sm:not-sr-only",
            )}
          >
            {label}
          </span>
        </button>
      ))}
    </div>
  );
}
