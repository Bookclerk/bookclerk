import { useState } from "react";
import { Download, Pause, Play } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { acquirableEditions, type Edition, type WorkDetail, type WorkFormat } from "@/lib/api";
import { storeLabel } from "@/lib/catalogTitle";
import { formatName, isAudioFormat } from "@/lib/formats";
import { formatDuration } from "@/lib/libraryFilters";
import { listingStore } from "@/lib/titleDetail";
import { foldLanguages, hasEdition, languagesOf, type BookVersion } from "@/lib/versions";
import { playWork, usePlayerState, webPlayer } from "@/lib/webPlayer";

/** Props of {@link BookVersions}. */
export interface BookVersionsProps {
  /** The versions of the format, those the library has first. */
  versions: readonly BookVersion[];
  /** The format they are of. */
  format: WorkFormat;
  /** The library's record, when it holds the book. */
  work: WorkDetail | null;
  /** Whether the viewer can play what is here. */
  canPlay: boolean;
  /** Queues editions to acquire, when the viewer may. */
  onAcquire?: (editions: string[]) => void;
  /** Whether that is being saved. */
  busy: boolean;
  /** Shows what went wrong, or clears it with null. */
  onProblem: (problem: string | null) => void;
}

/** Who published an edition, when, and where it is from. */
function editionFacts(edition: Edition): string {
  const published = edition.published_at ? new Date(edition.published_at) : null;
  const stores = [...new Set(edition.listings.map((l) => storeLabel(listingStore(l))))];
  return [
    edition.publisher,
    published && !Number.isNaN(published.getTime()) ? String(published.getUTCFullYear()) : null,
    stores.join(", "),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** The editions of one version, a line each. */
function EditionLines({ editions }: { editions: readonly Edition[] }) {
  return (
    <ul className="divide-y divide-ink/10 text-sm">
      {editions.map((edition) => (
        <li key={edition.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2">
          <span className="min-w-0 flex-1 break-words">
            {editionFacts(edition) || edition.title}
          </span>
          {hasEdition(edition) ? (
            <Badge className="bg-teal/15 text-teal-text">In the library</Badge>
          ) : null}
        </li>
      ))}
    </ul>
  );
}

/** Plays one version, or pauses it. */
function PlayVersion({
  work,
  version,
  edition,
  onProblem,
}: {
  work: WorkDetail;
  version: BookVersion;
  edition: Edition;
  onProblem: (problem: string | null) => void;
}) {
  const player = usePlayerState();
  const playingId = player.target?.editionId;
  // Whichever of its editions plays, the version does.
  const mine = player.status !== "error" && version.editions.some((e) => e.id === playingId);
  const playing = mine && (player.status === "playing" || player.status === "loading");
  return (
    <Button
      variant="secondary"
      className="min-h-10"
      aria-label={`${playing ? "Pause" : "Play"}: ${version.name}`}
      onClick={() => {
        onProblem(null);
        if (mine) {
          webPlayer().toggle();
          return;
        }
        void playWork(work.id, work, edition.id)
          .then(onProblem)
          .catch((err: unknown) =>
            onProblem(err instanceof Error ? err.message : "Could not play this version"),
          );
      }}
    >
      {playing ? (
        <Pause className="h-4 w-4 fill-current" aria-hidden />
      ) : (
        <Play className="h-4 w-4 fill-current" aria-hidden />
      )}
      {playing ? "Pause" : "Play"}
    </Button>
  );
}

/** One version: what sets it apart, what can be done with it, its editions. */
function VersionRow({
  version,
  only,
  format,
  work,
  canPlay,
  onAcquire,
  busy,
  onProblem,
}: Omit<BookVersionsProps, "versions"> & {
  version: BookVersion;
  /** Whether it is the only version, whose editions then show at once. */
  only: boolean;
}) {
  const { editions } = version;
  const playable =
    canPlay && isAudioFormat(format)
      ? editions.find((e) => e.acquire_status === "acquired")
      : undefined;
  const wanted = work
    ? acquirableEditions(work).filter((id) => editions.some((e) => e.id === id))
    : [];
  const about = [
    ...version.about,
    version.minutes ? formatDuration(version.minutes) : null,
    editions.length === 1 ? editionFacts(editions[0]!) : null,
  ];
  return (
    <li className="space-y-1 py-3">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <div className="min-w-0 flex-1 basis-52">
          <h3 className="font-semibold leading-snug break-words">{version.name}</h3>
          <p className="text-sm text-ink/75">{about.filter(Boolean).join(" · ")}</p>
        </div>
        {version.held ? <Badge className="bg-teal/15 text-teal-text">In the library</Badge> : null}
        {work && playable ? (
          <PlayVersion work={work} version={version} edition={playable} onProblem={onProblem} />
        ) : null}
        {onAcquire && wanted.length > 0 ? (
          <Button
            variant="secondary"
            className="min-h-10"
            disabled={busy}
            aria-label={`Acquire: ${version.name}`}
            onClick={() => onAcquire(wanted)}
          >
            <Download className="h-4 w-4" aria-hidden />
            Acquire
          </Button>
        ) : null}
      </div>
      {only ? <EditionLines editions={editions} /> : null}
      {!only && editions.length > 1 ? (
        <details className="text-sm">
          <summary className="w-fit cursor-pointer text-ink/75 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-teal">
            {editions.length} editions
          </summary>
          <EditionLines editions={editions} />
        </details>
      ) : null}
    </li>
  );
}

/**
 * The versions of a book in one format, each with what sets it apart and
 * its editions. Those in other languages fold behind a button that names
 * the languages.
 *
 * @param props - See {@link BookVersionsProps}.
 */
export function BookVersions({ versions, ...row }: BookVersionsProps) {
  const [unfolded, setUnfolded] = useState(false);
  const { shown, folded } = foldLanguages(versions);
  const listed = unfolded ? [...shown, ...folded] : shown;
  const languages = languagesOf(folded);
  return (
    <section
      id="versions"
      tabIndex={-1}
      aria-labelledby="book-versions"
      className="scroll-mt-4 space-y-2 outline-none"
    >
      <h2 id="book-versions" className="font-display text-2xl font-semibold">
        {versions.length > 1 ? `${formatName(row.format)} versions` : "Editions"}
      </h2>
      <ul className="divide-y divide-ink/10 border-y border-ink/10">
        {listed.map((version) => (
          <VersionRow key={version.key} version={version} only={versions.length === 1} {...row} />
        ))}
      </ul>
      {folded.length > 0 ? (
        <Button
          variant="secondary"
          className="min-h-10"
          aria-expanded={unfolded}
          onClick={() => setUnfolded((was) => !was)}
        >
          {unfolded ? `Hide ${languages}` : `Show ${languages}`}
        </Button>
      ) : null}
    </section>
  );
}
