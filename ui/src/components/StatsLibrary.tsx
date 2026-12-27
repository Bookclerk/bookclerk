import type { ReactNode } from "react";
import {
  BookLine,
  CoverButton,
  RankedNames,
  ShareLine,
  StatsBars,
  StatsCard,
  StatsNotice,
  StatsTotals,
  statsGridClass,
  type OpenWork,
} from "@/components/StatsParts";
import { useStatsRead } from "@/components/statsRead";
import type { WorkSummary } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { useOpenEntity } from "@/lib/entityNav";
import {
  counted,
  fetchLibraryStats,
  heardText,
  monthText,
  localDay,
  whenText,
  yearsGroups,
  type HeldName,
  type LibraryStats,
  worksById,
} from "@/lib/stats";

/** Names with their count of books. */
function heldNames(names: readonly HeldName[]) {
  return names.map(({ name, works }) => ({ name, value: works, text: counted(works, "book") }));
}

/** A group of lengths in words, such as `6 to 12 h`. */
function lengthText({ from_hours, to_hours }: LibraryStats["lengths"][number]): string {
  if (from_hours === 0) return `Under ${to_hours ?? 0} h`;
  return to_hours === null ? `Over ${from_hours} h` : `${from_hours} to ${to_hours} h`;
}

/** What stands under a bar of years: `1890s`, or the year it begins with. */
function yearsText(from: number, to: number): string {
  return to - from < 10 ? `${from}s` : String(from);
}

/** A card of ranked names, left out while there are none. */
function NamesCard({ title, names }: { title: string; names: readonly HeldName[] }) {
  if (names.length === 0) return null;
  return (
    <StatsCard title={title}>
      <RankedNames names={heldNames(names)} />
    </StatsCard>
  );
}

/** A card listing books, left out while there are none. */
function BooksCard({
  title,
  sub,
  books,
  end,
  onOpen,
}: {
  title: string;
  sub?: string;
  books: readonly WorkSummary[];
  end: (book: WorkSummary) => ReactNode;
  onOpen: OpenWork;
}) {
  if (books.length === 0) return null;
  return (
    <StatsCard title={title} sub={sub}>
      <ul>
        {books.map((book) => (
          <BookLine key={book.id} work={book} sub={book.authors} end={end(book)} onOpen={onOpen} />
        ))}
      </ul>
    </StatsCard>
  );
}

/** How much of the library somebody played, and what nobody has. */
function PlayedAndWaiting({
  books,
  readers,
  work,
  onOpen,
}: {
  books: number;
  readers: NonNullable<LibraryStats["readers"]>;
  work: (id: string) => WorkSummary | undefined;
  onOpen: OpenWork;
}) {
  const waiting = readers.waiting.slice(0, 4).flatMap((id) => work(id) ?? []);
  return (
    <StatsCard title="Played and waiting">
      <p className="font-display text-3xl font-bold text-ink">
        {readers.played.toLocaleString("en")} of {books.toLocaleString("en")} played
      </p>
      <ShareLine share={books > 0 ? readers.played / books : 0} thick />
      {waiting.length > 0 ? (
        <>
          <h3 className="pt-1 font-semibold text-ink">Waiting for a first listener</h3>
          <ul className="grid grid-cols-4 gap-3">
            {waiting.map((book) => (
              <li key={book.id} className="max-w-44">
                <CoverButton
                  work={book}
                  onOpen={onOpen}
                  size={360}
                  className="h-auto w-full rounded-lg"
                />
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </StatsCard>
  );
}

/**
 * What the library holds, of what the viewer may see of it.
 *
 * @param props - What opens a book, and the sign-in page.
 */
export function StatsLibrary({ onOpen, onLogout }: { onOpen: OpenWork; onLogout: () => void }) {
  const { answer, readAt, error } = useStatsRead(fetchLibraryStats, onLogout);
  const openEntity = useOpenEntity();
  if (!answer) return <StatsNotice error={error} />;
  const work = worksById(answer.works);
  const booksOf = (ids: readonly string[]) => ids.flatMap((id) => work(id) ?? []);
  const loved = new Map(answer.readers?.loved.map((entry) => [entry.work_id, entry]));
  const days = Math.round(answer.minutes / 1440);
  const series = answer.open_series.flatMap((entry) => {
    const book = work(entry.work_id);
    return book ? [{ ...entry, book }] : [];
  });
  const published = yearsGroups(answer.decades);
  if (answer.books === 0) {
    return (
      <StatsCard title="Nothing here yet">
        <p className="text-ink/80">The library's numbers show once it holds a book.</p>
      </StatsCard>
    );
  }
  return (
    <div className="space-y-5 sm:space-y-6">
      {error ? <StatsNotice error={error} /> : null}
      <div className={statsGridClass}>
        <StatsTotals
          totals={[
            {
              value: answer.books.toLocaleString("en"),
              name: answer.books === 1 ? "book" : "books",
              note:
                answer.added_lately > 0
                  ? `${answer.added_lately.toLocaleString("en")} added in 30 days`
                  : undefined,
            },
            {
              value: heardText(answer.minutes * 60_000),
              name: "of audio",
              note: days > 0 ? `${counted(days, "day")} without a break` : undefined,
            },
            { value: answer.authors.toLocaleString("en"), name: "authors" },
            { value: answer.narrators.toLocaleString("en"), name: "narrators" },
            { value: answer.series.toLocaleString("en"), name: "series" },
          ]}
        />
        <StatsCard title="Added each month">
          <StatsBars
            bars={answer.added.map(({ month, works }) => ({
              id: month,
              label: monthText(month, "short").slice(0, 1),
              name: monthText(month, "full"),
              value: works,
              text: counted(works, "book"),
            }))}
          />
        </StatsCard>
        <NamesCard title="Genres" names={answer.genres} />
        {published.length > 0 ? (
          <StatsCard title="When they came out">
            <StatsBars
              bars={published.map(({ from, to, works }, index) => ({
                id: String(from),
                // Few enough are named for the names to fit side by side.
                label: index % Math.ceil(published.length / 6) === 0 ? yearsText(from, to) : "",
                name: to - from < 10 ? `${from}s` : `${from} to ${to}`,
                value: works,
                text: counted(works, "book"),
              }))}
            />
          </StatsCard>
        ) : null}
        {answer.lengths.length > 0 ? (
          <StatsCard title="How long they are">
            <StatsBars
              bars={answer.lengths.map((group) => ({
                id: String(group.from_hours),
                label: lengthText(group),
                name: lengthText(group),
                value: group.works,
                text: counted(group.works, "book"),
              }))}
            />
          </StatsCard>
        ) : null}
        <NamesCard title="Authors with the most books" names={answer.top_authors} />
        <NamesCard title="Narrators with the most books" names={answer.top_narrators} />
        <NamesCard
          title="Where they came from"
          names={answer.sources.map(({ name, works }) => ({ name: storeLabel(name), works }))}
        />
        {answer.readers ? (
          <PlayedAndWaiting
            books={answer.books}
            readers={answer.readers}
            work={work}
            onOpen={onOpen}
          />
        ) : null}
        <BooksCard
          title="Longest books"
          books={booksOf(answer.longest)}
          end={(book) => heardText((book.length_minutes ?? 0) * 60_000)}
          onOpen={onOpen}
        />
        <BooksCard
          title="Newest books"
          books={booksOf(answer.newest)}
          end={(book) => whenText(book.added_at, readAt, localDay(new Date(book.added_at)))}
          onOpen={onOpen}
        />
        <BooksCard
          title="Loved by patrons"
          sub="Highest ratings, from three patrons up"
          books={booksOf([...loved.keys()])}
          end={(book) => `${(loved.get(book.id)?.rating ?? 0).toFixed(1)} of 5`}
          onOpen={onOpen}
        />
        {series.length > 0 ? (
          <StatsCard title="Series to finish">
            <ul>
              {series.map(({ series_id, name, held, known, book }) => (
                <BookLine
                  key={series_id}
                  work={book}
                  title={
                    <button
                      type="button"
                      onClick={() => openEntity({ kind: "series", id: series_id })}
                      className="max-w-full truncate rounded-sm font-semibold text-ink underline-offset-2 hover:underline focus-visible:outline-2 focus-visible:outline-teal"
                    >
                      {name}
                    </button>
                  }
                  sub={book.authors}
                  end={`${held} of ${known}`}
                  onOpen={onOpen}
                />
              ))}
            </ul>
          </StatsCard>
        ) : null}
      </div>
    </div>
  );
}
