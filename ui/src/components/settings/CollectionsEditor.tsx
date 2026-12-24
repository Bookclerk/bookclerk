import { useCallback, useState } from "react";
import { Actions, Field, Fields, Group, PageMessages } from "@/components/settings/rows";
import { Button } from "@/components/ui/button";
import { getCollections, isApiError, putCollections } from "@/lib/api";
import {
  MAX_COLLECTIONS,
  collectionsOf,
  collectionsProblem,
  draftsOf,
  type CollectionDraft,
} from "@/lib/collections";
import { useLoad } from "@/lib/hooks";

/** Props of {@link CollectionsEditor}. */
export interface CollectionsEditorProps {
  /** True while the person may not change them. */
  disabled?: boolean;
}

/**
 * Edits the library's collections: named groups of storage folders. A book
 * whose files sit under one of a collection's folders is in it, so the
 * Library filters by collection and a patron scope can show or hide one.
 */
export function CollectionsEditor({ disabled = false }: CollectionsEditorProps) {
  const [loaded, setLoaded] = useState(false);
  const [drafts, setDrafts] = useState<CollectionDraft[]>([]);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);

  const read = useCallback(async () => {
    try {
      const res = await getCollections();
      setDrafts(draftsOf(res.collections));
      setDirty(false);
      setLoaded(true);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The collections could not be read.");
    }
  }, []);

  const load = useCallback(() => {
    setLoaded(false);
    setError(null);
    return read();
  }, [read]);

  useLoad(read);

  function edit(next: CollectionDraft[]) {
    setDrafts(next);
    setDirty(true);
    setSaved(false);
  }

  function setRow(index: number, patch: Partial<CollectionDraft>) {
    edit(drafts.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  }

  async function save() {
    setSaving(true);
    setError(null);
    try {
      const res = await putCollections({ collections: collectionsOf(drafts) });
      setDrafts(draftsOf(res.collections));
      setDirty(false);
      setSaved(true);
    } catch (err) {
      setError(isApiError(err) ? err.message : "The collections could not be saved.");
    } finally {
      setSaving(false);
    }
  }

  const problem = collectionsProblem(collectionsOf(drafts));
  const editable = loaded && !disabled && !saving;

  return (
    <Group
      title="Collections"
      sub="A collection is every book stored in the folders you name, such as kids/. The Library can show one, and a rule above can show or hide it. Changing collections indexes the Library again."
    >
      {error ? (
        <div className="space-y-2 py-3">
          <PageMessages error={error} />
          {loaded ? null : (
            <Button type="button" variant="secondary" onClick={() => void load()}>
              Try again
            </Button>
          )}
        </div>
      ) : null}
      {!loaded && !error ? <p className="py-4 text-ink/70">Loading…</p> : null}
      {loaded && drafts.length === 0 ? (
        <p className="py-4 text-ink/70">No collections yet.</p>
      ) : null}
      {drafts.map((row, index) => (
        <div key={index} className="flex flex-wrap items-end gap-x-2 gap-y-1.5 py-3">
          <div className="min-w-0 flex-1 basis-72">
            <Fields>
              <Field
                label="Name"
                placeholder="Kids"
                value={row.name}
                disabled={!editable}
                onChange={(e) => setRow(index, { name: e.target.value })}
              />
              <Field
                label="Folders, separated by commas"
                placeholder="kids/"
                value={row.prefixes}
                disabled={!editable}
                onChange={(e) => setRow(index, { prefixes: e.target.value })}
              />
            </Fields>
          </div>
          <Button
            type="button"
            variant="ghost"
            className="min-h-10"
            aria-label={`Remove ${row.name.trim() || `collection ${index + 1}`}`}
            disabled={!editable}
            onClick={() => edit(drafts.filter((_, i) => i !== index))}
          >
            Remove
          </Button>
        </div>
      ))}
      {loaded ? (
        <div className="py-3">
          <Actions>
            <Button
              type="button"
              variant="ghost"
              disabled={!editable || drafts.length >= MAX_COLLECTIONS}
              onClick={() => edit([...drafts, { name: "", prefixes: "" }])}
            >
              Add a collection
            </Button>
            <Button
              type="button"
              variant="secondary"
              disabled={!editable || !dirty || problem !== null}
              onClick={() => void save()}
            >
              Save collections
            </Button>
            <span className="text-ink/70" role="status">
              {saved && !dirty ? "Saved" : dirty && !problem ? "Not saved yet" : ""}
            </span>
            {dirty && problem ? <span className="text-brick-text">{problem}</span> : null}
          </Actions>
        </div>
      ) : null}
    </Group>
  );
}
