import { useCallback, useEffect, useState } from "react";
import { Group, PageMessages, Row } from "@/components/settings/rows";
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
 * Other libraries: link the patron's own account on each library this
 * server is a branch of, so their listening positions, ratings, reviews, taste
 * and follows follow them between the two. Says so when the server joined no
 * library.
 *
 * Linking sends the browser to the library's sign-in page, where the
 * patron signs in with their account there and approves the link.
 */
export function LinkedLibrariesGroup() {
  // None until the first read answers, so "no library" is never a guess.
  const [libraries, setLibraries] = useState<LinkedLibraryView[] | null>(null);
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

  return (
    <Group
      title="Linked to your account"
      sub="Your place in each book, ratings, reviews, taste and follows stay the same in both, and that library's picks show in Discover. It also hears which books your store accounts hold. Files, sign-ins and store accounts never cross. Whoever runs a server can read what is stored on it. Unlinking deletes here what came from the library."
    >
      {error || notice ? (
        <div className="py-3">
          <PageMessages error={error} notice={notice} />
        </div>
      ) : null}
      {libraries === null ? (
        error ? null : (
          <p className="py-4 text-ink/70">Loading…</p>
        )
      ) : libraries.length === 0 ? (
        <p className="py-4 text-ink/70">
          This server is not a branch of another library, so there is nothing to link.
        </p>
      ) : (
        libraries.map((library) => (
          <Row
            key={library.library_id}
            label={library.name}
            sub={stateLine(library)}
            action={
              library.state === "this_branch" ? null : (
                <span className="flex flex-wrap gap-2">
                  {library.state === "linked" ? null : (
                    <Button
                      type="button"
                      variant="secondary"
                      disabled={busy !== null}
                      aria-label={
                        library.state === "signed_out"
                          ? `Link again to ${library.name}`
                          : `Link my account on ${library.name}`
                      }
                      onClick={() => void link(library)}
                    >
                      {library.state === "signed_out" ? "Link again" : "Link my account"}
                    </Button>
                  )}
                  {library.state === "not_linked" ? null : (
                    <Button
                      type="button"
                      variant="ghost"
                      disabled={busy !== null}
                      aria-label={`Unlink ${library.name}`}
                      onClick={() => void unlink(library)}
                    >
                      Unlink
                    </Button>
                  )}
                </span>
              )
            }
          />
        ))
      )}
    </Group>
  );
}
