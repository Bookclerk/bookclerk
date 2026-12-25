import type { ReactNode } from "react";
import { useOpenEntity } from "@/lib/entityNav";
import { pathForEntity, type EntityRoute } from "@/lib/routes";

/**
 * A link to a series, author or narrator page that opens it inside the app;
 * a new tab or window still works.
 *
 * @param props - The page, `className`, `fromLibrary` to keep the Library as
 *   the current view there, and the link's content.
 */
export function EntityLinkButton({
  route,
  className = "font-semibold text-teal-text hover:underline",
  fromLibrary = false,
  children,
}: {
  route: EntityRoute;
  className?: string;
  fromLibrary?: boolean;
  children: ReactNode;
}) {
  const open = useOpenEntity();
  return (
    <a
      href={`${pathForEntity(route)}${fromLibrary ? "?from=library" : ""}`}
      onClick={(e) => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
        e.preventDefault();
        open(route);
      }}
      className={className}
    >
      {children}
    </a>
  );
}
