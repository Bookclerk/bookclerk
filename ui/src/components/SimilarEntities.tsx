import { CoverStack } from "@/components/CoverFan";
import { EntityLinkButton } from "@/components/EntityLinkButton";
import { PersonPortrait } from "@/components/PersonAbout";
import { TasteMatch } from "@/components/TasteMatch";
import type { PersonRole, SimilarEntity } from "@/lib/api";
import { countHeld } from "@/lib/entityText";

/** What the section is called and how it is ordered, by what is compared. */
const WORDS: Record<"series" | PersonRole, { title: string; order: string }> = {
  series: {
    title: "Similar series",
    order: "From your library and your stores, closest first",
  },
  author: {
    title: "Similar authors",
    order: "They write the same kinds of books, closest first",
  },
  narrator: {
    title: "Similar narrators",
    order: "They read the same kinds of books, closest first",
  },
};

/**
 * The series, authors or narrators most like the page's own, across the
 * whole page under a line: a row that scrolls sideways, or a grid on a very
 * wide window. The cards of a row are as tall as the tallest of them. Renders
 * nothing when there are none.
 *
 * @param props - What is compared, a series or a person in the role they are
 *   best known for, and the ones to list, closest first.
 */
export function SimilarEntities({
  kind,
  similar,
}: {
  kind: "series" | PersonRole;
  similar: readonly SimilarEntity[];
}) {
  if (similar.length === 0) return null;
  const { title, order } = WORDS[kind];
  return (
    <section
      aria-labelledby="similar-entities"
      className="flex flex-col gap-4 border-t border-ink/15 pt-6"
    >
      <div>
        <h2 id="similar-entities" className="font-display text-2xl font-semibold text-ink">
          {title}
        </h2>
        <p className="text-ink/70">{order}</p>
      </div>
      <ul className="-mx-3 flex gap-3 overflow-x-auto px-3 pt-1 pb-3 sm:-mx-5 sm:gap-5 sm:px-5 min-[152rem]:grid min-[152rem]:grid-cols-5 min-[152rem]:overflow-visible">
        {similar.map((entity) => (
          <li
            key={entity.id}
            className={
              kind === "series"
                ? "w-48 shrink-0 sm:w-58 min-[152rem]:w-auto"
                : "w-39 shrink-0 sm:w-51 min-[152rem]:w-auto"
            }
          >
            <EntityLinkButton
              route={{ kind: kind === "series" ? "series" : "people", id: entity.id }}
              className="group flex h-full w-full flex-col gap-3 rounded-xl bg-card p-3 shadow-sm focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal min-[152rem]:flex-row min-[152rem]:items-center min-[152rem]:gap-5"
            >
              {kind === "series" ? (
                <CoverStack
                  paths={entity.covers.flatMap((c) => (c.cover_path ? [c.cover_path] : []))}
                  books={entity.books}
                  className="aspect-[5/4] w-full min-[152rem]:w-50"
                />
              ) : (
                <PersonPortrait
                  name={entity.name}
                  path={entity.image_path}
                  className="aspect-[5/6] h-auto w-full rounded-xl min-[152rem]:w-38"
                />
              )}
              <span className="flex min-w-0 flex-col gap-0.5">
                <span className="font-display text-lg leading-snug font-semibold text-ink group-hover:underline">
                  {entity.name}
                </span>
                {entity.authors.length > 0 ? (
                  <span className="text-ink/70">
                    {entity.authors.map((a) => a.name).join(", ")}
                  </span>
                ) : null}
                <span className="flex flex-wrap gap-x-2.5 text-sm text-ink/70">
                  {countHeld(entity.books, entity.held)}
                  <TasteMatch match={entity.taste_match} of="books" />
                </span>
                {entity.shared.length > 0 ? (
                  <span className="text-sm text-teal-text">{entity.shared.join(", ")}</span>
                ) : null}
              </span>
            </EntityLinkButton>
          </li>
        ))}
      </ul>
    </section>
  );
}
