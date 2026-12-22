import { useCallback, useEffect, useState } from "react";
import { Link2 } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  fetchLinkedLibraries,
  linkErrorMessage,
  startLibraryLink,
  unlinkLibrary,
  type LinkedLibraryView,
} from "@/lib/linkedLibraries";

/**
 * A date as the list shows it.
 *
 * @param iso - An RFC 3339 time.
 * @returns The local date.
 */
function when(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime())
    ? iso
    : date.toLocaleDateString(undefined, { dateStyle: "medium" });
}

/**
 * The line under a library's name.
 *
 * @param library - One library.
 * @returns What its state means for the patron.
 */
function stateLine(library: LinkedLibraryView): string {
  switch (library.state) {
    case "linked": {
      const who = library.display_name?.trim();
      const since = library.linked_at ? ` since ${when(library.linked_at)}` : "";
      return who ? `Linked as ${who}${since}.` : `Linked${since}.`;
    }
    case "signed_out":
      return "The library ended this link. Link again to keep your state in step.";
    case "not_linked":
      return "Not linked. Your state here and there stays apart.";
    case "this_branch":
      return "Your state already follows you: this server is linked to that library as you.";
  }
}

/**
 * Account settings: link the patron's own account on each library this
 * server is a branch of, so their listening positions, ratings, reviews, taste
 * and follows follow them between the two. Hidden when the server joined no
 * library.
 *
 * Linking sends the browser to the library's sign-in page, where the
 * patron signs in with their account there and approves the link.
 */
export function LinkedLibrariesSection() {
  const [libraries, setLibraries] = useState<LinkedLibraryView[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setLibraries((await fetchLinkedLibraries()).libraries);
    } catch (err) {
      setError(linkErrorMessage(err, "Could not read your linked libraries."));
    }
  }, []);

  useEffect(() => {
    let cancelled = false;
    fetchLinkedLibraries()
      .then(({ libraries: list }) => {
        if (!cancelled) setLibraries(list);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(linkErrorMessage(err, "Could not read your linked libraries."));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function link(library: LinkedLibraryView) {
    setBusy(library.library_id);
    setError(null);
    setNotice(null);
    try {
      const started = await startLibraryLink(library.library_id);
      window.location.assign(started.authorize_url);
    } catch (err) {
      setError(linkErrorMessage(err, "Could not start the link."));
      setBusy(null);
    }
  }

  async function unlink(library: LinkedLibraryView) {
    setBusy(library.library_id);
    setError(null);
    setNotice(null);
    try {
      const done = await unlinkLibrary(library.library_id);
      setNotice(
        done.library_signed_out
          ? `Unlinked ${library.name}. What crossed from it is gone from here.`
          : `Unlinked ${library.name} here. The library didn't confirm it ended the link: if a "Linked account" session still shows in your settings there, end it.`,
      );
      await refresh();
    } catch (err) {
      setError(linkErrorMessage(err, "Could not unlink the library."));
    } finally {
      setBusy(null);
    }
  }

  if (libraries.length === 0 && !error) return null;

  return (
    <section className="space-y-3">
      <div className="space-y-1">
        <h2 className="flex items-center gap-2 text-lg font-semibold text-ink">
          <Link2 className="h-4 w-4 text-ink/70" />
          Linked libraries
        </h2>
        <p className="text-sm text-ink/70">
          This server is a branch of the libraries below. Link your account on one to keep your
          listening positions, ratings, reviews, taste and follows in step between the two, and to
          see its picks in Discover. It also says which books your store accounts hold, but no
          files, sign-ins or store accounts cross. Whoever runs each server can read what is stored
          on it. Unlinking deletes here what came from the library.
        </p>
      </div>
      {notice ? (
        <p className="text-sm text-ink/75" role="status">
          {notice}
        </p>
      ) : null}
      {error ? (
        <p className="text-sm font-medium text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
      {libraries.length > 0 ? (
        <ul className="divide-y divide-ink/10 rounded-md border border-ink/10">
          {libraries.map((library) => (
            <li
              key={library.library_id}
              className="flex flex-wrap items-center justify-between gap-3 p-3"
            >
              <div className="min-w-0">
                <p className="flex items-center gap-2 truncate text-sm font-medium text-ink">
                  {library.name}
                  {library.state === "linked" ? (
                    <Badge className="bg-teal/15 text-ink normal-case tracking-normal">
                      Linked
                    </Badge>
                  ) : null}
                </p>
                <p className="text-xs text-ink/70">{stateLine(library)}</p>
              </div>
              {library.state === "this_branch" ? null : (
                <div className="flex gap-2">
                  {library.state === "linked" ? null : (
                    <Button
                      type="button"
                      disabled={busy !== null}
                      onClick={() => void link(library)}
                    >
                      {library.state === "signed_out" ? "Link again" : "Link my account"}
                    </Button>
                  )}
                  {library.state === "not_linked" ? null : (
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={busy !== null}
                      onClick={() => void unlink(library)}
                    >
                      Unlink
                    </Button>
                  )}
                </div>
              )}
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  );
}
