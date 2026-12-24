import { useState } from "react";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { OwnState } from "@/components/useOwnState";
import { ownTags, tagsLine, tagsProblem } from "@/lib/ownShelf";

/**
 * The patron's own tags of a book: each can be taken off, and a field adds
 * more (a space separates tags).
 *
 * @param props - The patron's state.
 */
export function BookTags({ own }: { own: OwnState }) {
  const [draft, setDraft] = useState("");
  const tags = ownTags(own.stored.tags);
  const next = ownTags([...tags, draft].join(" "));
  const problem = tagsProblem(next);
  return (
    <section className="space-y-3" aria-labelledby="book-tags">
      <div className="flex flex-wrap items-baseline gap-x-3">
        <h2 id="book-tags" className="font-display text-xl font-semibold">
          Your tags
        </h2>
        <p className="text-sm text-ink/70">Only you see these</p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {tags.length > 0 ? (
          <ul className="contents">
            {tags.map((tag) => (
              <li
                key={tag}
                className="flex min-h-10 min-w-0 items-center rounded-full bg-teal/15 pl-4 font-semibold"
              >
                <span className="min-w-0 truncate">{tag}</span>
                <button
                  type="button"
                  aria-label={`Remove ${tag}`}
                  disabled={own.saving}
                  className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full text-ink/70 hover:text-ink focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-teal disabled:opacity-50"
                  onClick={() => void own.save({ tags: tagsLine(tags.filter((t) => t !== tag)) })}
                >
                  <X className="h-4 w-4" aria-hidden />
                </button>
              </li>
            ))}
          </ul>
        ) : null}
        <form
          className="flex min-w-0 items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (draft.trim() === "" || problem) return;
            void own.save({ tags: tagsLine(next) }).then((saved) => {
              if (saved) setDraft("");
            });
          }}
        >
          <Input
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            placeholder="Add a tag"
            aria-label="Add a tag"
            aria-invalid={problem !== null}
            disabled={own.saving}
            className="min-h-10 w-40 rounded-full px-4"
          />
          {draft.trim() !== "" ? (
            <Button type="submit" variant="secondary" disabled={own.saving || problem !== null}>
              Add
            </Button>
          ) : null}
        </form>
      </div>
      {problem ? (
        <p role="alert" className="text-sm text-brick-text">
          {problem}
        </p>
      ) : null}
    </section>
  );
}
