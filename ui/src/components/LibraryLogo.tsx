import { useContext } from "react";
import { BookclerkLogo } from "@/components/BookclerkLogo";
import { ThemeContext } from "@/components/useTheme";
import { useLibraryTheme } from "@/lib/libraryTheme";
import { cn } from "@/lib/utils";

/** The library's own logo for the appearance on show, or `null` without one. */
function useThemeLogo() {
  const logos = useLibraryTheme()?.logos;
  const dark = useContext(ThemeContext)?.resolved === "dark";
  return logos ? { ...(dark ? logos.dark : logos.light), alt: logos.alt } : null;
}

/**
 * The library's logo: the one its theme brings, or Bookclerk's.
 *
 * @param props - Size and spacing classes.
 */
export function LibraryLogo({ className }: { className?: string }) {
  const logo = useThemeLogo();
  if (!logo) return <BookclerkLogo className={className} />;
  return (
    <img
      src={logo.url}
      alt={logo.alt}
      width={logo.width}
      height={logo.height}
      className={cn("max-w-full object-contain object-left", className)}
    />
  );
}

/** What stands over the sign-in form: the library's logo, or Bookclerk's mark and name. */
export function LibraryMark() {
  const logo = useThemeLogo();
  if (logo) {
    return (
      <img
        src={logo.url}
        alt={logo.alt}
        width={logo.width}
        height={logo.height}
        className="mx-auto h-20 w-auto max-w-full object-contain short:h-14"
      />
    );
  }
  return (
    <>
      <img src="/bookclerk-mark.svg" alt="" className="mx-auto h-20 w-20 short:h-14 short:w-14" />
      <p className="mt-2 font-display text-lg font-semibold text-ink/70">Bookclerk</p>
    </>
  );
}
