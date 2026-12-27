import type { ReactNode } from "react";

/**
 * A page's name, what the page is for, and the page's own actions beside it.
 *
 * @param props - `title` is the page's `h1`, `id` names it for
 *   `aria-labelledby`, `children` is the text under it, and `actions` are
 *   buttons at the end of the row (below the text on a narrow screen when
 *   they do not fit).
 */
export function PageHeading({
  title,
  id,
  actions,
  children,
}: {
  title: ReactNode;
  id?: string;
  actions?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-3">
      <div className="min-w-0 flex-1 basis-72 space-y-1">
        <h1
          id={id}
          className="font-display text-2xl font-semibold tracking-tight text-ink short:text-xl"
        >
          {title}
        </h1>
        {children}
      </div>
      {actions ? (
        <div className="flex max-w-full shrink-0 flex-wrap items-center gap-2">{actions}</div>
      ) : null}
    </div>
  );
}
