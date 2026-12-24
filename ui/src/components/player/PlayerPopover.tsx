import { useEffect, useRef, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/** What the keyboard stops at inside a popover. */
const STOPS =
  "button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), a[href]";

/**
 * A panel over a player: one of its tools, or its lists. The keyboard
 * moves into it and goes round it; Escape or a press outside closes it and
 * goes back to the button that opened it.
 *
 * @param props - `label` names it to a screen reader; `className` places
 *   it; `shade` darkens what is behind it; `onClose` closes it.
 */
export function PlayerPopover({
  label,
  className,
  shade = false,
  onClose,
  children,
}: {
  label: string;
  className?: string;
  shade?: boolean;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const opener = document.activeElement;
    const panel = ref.current;
    if (panel && !panel.contains(opener)) panel.focus({ preventScroll: true });
    return () => {
      if (opener instanceof HTMLElement && opener.isConnected) {
        opener.focus({ preventScroll: true });
      }
    };
  }, []);
  return (
    <>
      <button
        type="button"
        aria-label="Close"
        tabIndex={-1}
        className={cn("fixed inset-0 z-40 cursor-default", shade && "bg-[#040a10]/50")}
        onClick={onClose}
      />
      <div
        ref={ref}
        role="dialog"
        aria-label={label}
        tabIndex={-1}
        className={cn(
          "fixed z-40 flex flex-col gap-3.5 overflow-y-auto overscroll-contain rounded-2xl bg-player-panel p-4.5 text-player-text shadow-2xl outline-none",
          className,
        )}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            // Only the panel closes; a full player under it stays.
            event.stopPropagation();
            onClose();
            return;
          }
          if (event.key !== "Tab") return;
          const panel = ref.current;
          const stops = [...(panel?.querySelectorAll<HTMLElement>(STOPS) ?? [])];
          const first = stops[0];
          const last = stops[stops.length - 1];
          const active = document.activeElement;
          const next =
            event.shiftKey && (active === first || active === panel)
              ? last
              : !event.shiftKey && active === last
                ? first
                : null;
          event.stopPropagation();
          if (next) {
            event.preventDefault();
            next.focus();
          }
        }}
      >
        {children}
      </div>
    </>
  );
}
