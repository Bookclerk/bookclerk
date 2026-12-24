import { useEffect, useState } from "react";
import { Group, Row, SwitchRow } from "@/components/settings/rows";
import { fetchCatalogListing, isApiError, setCatalogListing } from "@/lib/api";

/**
 * Other libraries → "List my books to joined libraries": whether a library this
 * server is a branch of hears that the branch can supply the signed-in
 * user's books. Hidden while this server has joined no library, and for an
 * account that has no first-party user.
 */
export function CatalogListingGroup() {
  const [listed, setListed] = useState<boolean | null>(null);
  const [libraries, setLibraries] = useState(0);
  const [always, setAlways] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    fetchCatalogListing()
      .then((view) => {
        if (cancelled) return;
        setListed(view.listed);
        setLibraries(view.libraries);
        setAlways(view.always_listed);
      })
      .catch(() => {
        // No first-party user (operator token) or not signed in: nothing to show.
        if (!cancelled) setListed(null);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  if (listed === null || libraries === 0) return null;

  async function save(next: boolean) {
    setBusy(true);
    setError(null);
    try {
      const view = await setCatalogListing(next);
      setListed(view.listed);
      setLibraries(view.libraries);
      setAlways(view.always_listed);
    } catch (err) {
      setError(isApiError(err) ? err.message : "Could not save.");
    } finally {
      setBusy(false);
    }
  }

  const joined = libraries === 1 ? "a library" : `${libraries} libraries`;

  return (
    <Group title="What libraries can ask">
      {always ? (
        <Row
          label="List my books to joined libraries"
          sub={`This server is a branch of ${joined}. As an Owner, your books are always listed: when one asks about a title, it hears that this branch can supply it if you have it. Only which book and store is sent, never your account.`}
          value="Always on"
        />
      ) : (
        <SwitchRow
          label="List my books to joined libraries"
          sub={`This server is a branch of ${joined}. When one asks about a title, it hears that this branch can supply it if you have it, and from which store, never your account. Nothing is sent until it asks. Turning this off can take up to two days to reach the library.`}
          checked={listed}
          disabled={busy}
          onChange={(next) => void save(next)}
        />
      )}
      {error ? (
        <p className="py-3 font-semibold text-brick-text" role="alert">
          {error}
        </p>
      ) : null}
    </Group>
  );
}
