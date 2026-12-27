import {
  CoverButton,
  PatronPicture,
  StatsCard,
  quietClass,
  type OpenWork,
} from "@/components/StatsParts";
import { useStatsRead, useStatsRefresh } from "@/components/statsRead";
import { RadarIcon, TasteMatch } from "@/components/TasteMatch";
import { fetchTasteStats, joinNames, patronName, worksById } from "@/lib/stats";
import { cn } from "@/lib/utils";

/** How often the cards are read again, in milliseconds: tastes change slowly. */
const REFRESH_MS = 10 * 60_000;

/**
 * The cards of the Stats page that go by taste: the patrons whose taste is
 * closest to the viewer's, and books others finished that fit it. A card with
 * nothing to show is left out, and so are both when they could not be read:
 * the rest of the page does not need them.
 *
 * @param props - The viewer, and handlers.
 */
export function StatsTaste({
  viewer,
  onOpen,
  onLogout,
}: {
  viewer: number | undefined;
  onOpen: OpenWork;
  onLogout: () => void;
}) {
  const { answer, reload } = useStatsRead(fetchTasteStats, onLogout);
  useStatsRefresh(reload, REFRESH_MS);
  if (!answer) return null;
  const patrons = new Map(answer.patrons.map((patron) => [patron.user_id, patron]));
  const work = worksById(answer.works);
  const fitting = answer.fitting.flatMap((entry) => {
    const book = work(entry.work_id);
    return book ? [{ ...entry, book }] : [];
  });
  return (
    <>
      {answer.closest.length > 0 ? (
        <StatsCard title="Closest to your taste" sub="Taste profiles compared">
          <ul>
            {answer.closest.map(({ user_id, alike, genre }) => (
              <li
                key={user_id}
                className="flex items-center gap-3 border-b border-ink/10 py-2.5 first:pt-0 last:border-0 last:pb-0"
              >
                <PatronPicture patron={patrons.get(user_id)} className="h-10 w-10" />
                <span className="min-w-0 flex-1">
                  <span className="block truncate font-semibold text-ink">
                    {patronName(patrons.get(user_id), viewer)}
                  </span>
                  {genre ? (
                    <span className={cn("block", quietClass)}>You both like {genre}</span>
                  ) : null}
                </span>
                <span className="inline-flex shrink-0 items-center gap-[0.3em] font-semibold text-teal-text tabular-nums">
                  <RadarIcon />
                  {alike}% alike
                </span>
              </li>
            ))}
          </ul>
        </StatsCard>
      ) : null}
      {fitting.length > 0 ? (
        <StatsCard title="Others finished these, and they fit you">
          {/* Four books: two by two, or all in a row, never three and one. */}
          <div className="@container">
            <ul className="grid grid-cols-2 gap-4 @lg:grid-cols-4">
              {fitting.map(({ book, finished_by }) => {
                const names = joinNames(
                  finished_by.map((id) => patronName(patrons.get(id), viewer)),
                );
                return (
                  <li key={book.id} className="min-w-0 space-y-1.5">
                    <CoverButton
                      work={book}
                      onOpen={onOpen}
                      size={360}
                      className="h-auto w-full rounded-lg"
                    />
                    <span className="block truncate font-semibold text-ink" title={book.title}>
                      {book.title}
                    </span>
                    <span className={cn("block truncate", quietClass)} title={names}>
                      {names}
                    </span>
                    <TasteMatch match={book.taste_match} className="text-sm" />
                  </li>
                );
              })}
            </ul>
          </div>
        </StatsCard>
      ) : null}
    </>
  );
}
