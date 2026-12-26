/**
 * The player's five lists: chapters, what is up next, the other patrons,
 * the bookmarks and where the listener was before.
 */
import { useId, useRef, useState, type ReactNode } from "react";
import { Bookmark, Check, GripVertical, Headphones, Pencil, Play, X } from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { Face, PlayerIconButton } from "@/components/player/parts";
import { playerButton, playerFocus, playerLine } from "@/components/player/playerClasses";
import { userFacingApiError, type WorkSummary } from "@/lib/api";
import { formatDuration } from "@/lib/libraryFilters";
import { beside, heardTo, patronName, placeText, safeLine, safeWith } from "@/lib/patronPlaces";
import type { PatronInBook } from "@/lib/playback";
import type { Player, PlayerState } from "@/lib/player";
import { PLAYER_LISTS, type PlayerList } from "@/lib/playerAddress";
import {
  historyRows,
  nextLine,
  type NextInSeries,
  type PlayerActions,
  type PlayerExtras,
} from "@/lib/playerExtras";
import { changePlayerSettings, type PlayerSettings } from "@/lib/playerSettings";
import { chapterAt, chapterEnd, formatClock } from "@/lib/playerTimeline";
import { rowOffersPlay } from "@/lib/playTarget";
import { cn } from "@/lib/utils";

/** The tabs' names. */
const NAMES: Record<PlayerList, string> = {
  chapters: "Chapters",
  "up-next": "Up next",
  patrons: "Patrons",
  bookmarks: "Bookmarks",
  history: "History",
};

/** Text that says something quieter than the rest. */
const quiet = "text-player-dim";

/** A row that is one button across the list. */
const wideRow = cn(
  "flex min-h-12 w-full items-center gap-3 px-2.5 py-1.5 text-left text-[1.0625rem] hover:bg-player-text/10",
  playerFocus,
);

/** What the lists are drawn from. */
export interface PlayerListsProps {
  /** Takes the lists' commands. */
  player: Pick<Player, "jump" | "editBookmark" | "removeBookmark">;
  /** What plays. */
  state: PlayerState;
  /** How the listener set the player. */
  settings: PlayerSettings;
  /** What is loaded around the book. */
  extras: PlayerExtras;
  /** The commands beyond the engine's. */
  actions: PlayerActions;
  /** Opens the new bookmark dialog. */
  onMark: () => void;
}

/**
 * The tabs and the list picked.
 *
 * @param props - What the lists are drawn from, which `list` shows and
 *   `onList` picking another.
 */
export function PlayerLists({
  list,
  onList,
  ...rest
}: PlayerListsProps & { list: PlayerList; onList: (list: PlayerList) => void }) {
  const id = useId();
  const [failure, setFailure] = useState<string | null>(null);

  /** Runs a request, saying so when it fails. */
  function run(action: Promise<void>, words: string) {
    setFailure(null);
    action.catch((err: unknown) => setFailure(userFacingApiError(err, words)));
  }

  const panels: Record<PlayerList, ReactNode> = {
    chapters: <Chapters {...rest} />,
    "up-next": <UpNextList {...rest} run={run} />,
    patrons: <PatronsList {...rest} run={run} />,
    bookmarks: <Bookmarks {...rest} run={run} />,
    history: <History {...rest} />,
  };
  return (
    <div className="flex min-w-0 flex-col">
      <div
        role="tablist"
        aria-label="Player lists"
        className="sticky top-0 z-10 mb-3 flex shrink-0 gap-0.5 overflow-x-auto rounded-xl bg-player-text/6 p-1 [scrollbar-width:none]"
        onKeyDown={(event) => {
          const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
          if (step === 0) return;
          event.preventDefault();
          const count = PLAYER_LISTS.length;
          const next = PLAYER_LISTS[(PLAYER_LISTS.indexOf(list) + step + count) % count];
          onList(next);
          document.getElementById(`${id}-${next}`)?.focus();
        }}
      >
        {PLAYER_LISTS.map((name) => (
          <button
            key={name}
            id={`${id}-${name}`}
            type="button"
            role="tab"
            aria-selected={name === list}
            aria-controls={`${id}-panel`}
            tabIndex={name === list ? 0 : -1}
            className={cn(
              playerButton,
              "flex-1 shrink-0 px-1.25 text-sm focus-visible:-outline-offset-2 sm:px-2.25 sm:text-[0.9375rem]",
              name === list && "bg-player-text/20",
            )}
            onClick={() => onList(name)}
          >
            {NAMES[name]}
          </button>
        ))}
      </div>
      {failure ? (
        <p role="alert" className="pb-2 font-medium text-player-accent">
          {failure}
        </p>
      ) : null}
      <div role="tabpanel" id={`${id}-panel`} aria-labelledby={`${id}-${list}`}>
        {panels[list]}
      </div>
    </div>
  );
}

/** Runs a request and shows what went wrong. */
type Run = (action: Promise<void>, words: string) => void;

/** The chapters, those behind the listener ticked off. */
function Chapters({ player, state }: PlayerListsProps) {
  const { chapters, positionMs, durationMs } = state;
  const current = chapterAt(chapters, positionMs);
  if (chapters.length === 0) {
    return <p className={quiet}>This book has no chapters.</p>;
  }
  return (
    <ol className="flex flex-col gap-0.5">
      {chapters.map((chapter, index) => {
        const playing = index === current;
        const end = chapterEnd(chapters, index, durationMs);
        const heard = end <= positionMs && index < current;
        return (
          <li key={`${index}-${chapter.start_ms}`}>
            <button
              type="button"
              aria-current={playing ? "true" : undefined}
              className={cn(
                wideRow,
                "rounded-lg",
                heard && "text-player-dim/80",
                playing &&
                  "bg-player-text/15 font-bold shadow-[inset_4px_0_0_var(--color-player-accent)]",
              )}
              style={
                chapter.depth > 0
                  ? { paddingLeft: `${0.625 + Math.min(chapter.depth, 7)}rem` }
                  : undefined
              }
              onClick={() => player.jump(chapter.start_ms, "chapter")}
            >
              <span className="sr-only">Go to</span>
              <span className="flex w-6 shrink-0 justify-end text-[0.9375rem] tabular-nums opacity-85">
                {heard ? (
                  <>
                    <Check aria-hidden="true" className="h-4 w-4" />
                    <span className="sr-only">Heard,</span>
                  </>
                ) : (
                  index + 1
                )}
              </span>
              <span className="min-w-0 flex-1">{chapter.title}</span>
              <span className="shrink-0 tabular-nums">
                {playing
                  ? `−${formatClock(end - positionMs)}`
                  : formatClock(Math.max(0, end - chapter.start_ms))}
              </span>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

/** A list's heading. */
function ListHeading({ children }: { children: ReactNode }) {
  return <h3 className="pt-2.5 pb-1 font-display text-[1.1875rem] font-semibold">{children}</h3>;
}

/** The cover, title and one line of a book in a list. */
function BookLines({ title, line }: { title: string; line: string }) {
  return (
    <span className="flex min-w-0 flex-1 flex-col">
      <b className="truncate text-[1.0625rem]">{title}</b>
      <span className={cn("truncate text-[0.9375rem]", quiet)}>{line}</span>
    </span>
  );
}

/** What plays after this book, and the next one of its series. */
function UpNextList({ settings, extras, actions, run }: PlayerListsProps & { run: Run }) {
  const { upNext, nextInSeries: next } = extras;
  const dragged = useRef<string | null>(null);
  const works = upNext ?? [];
  const queued = new Set(works.map((work) => work.id));
  const move = (work: WorkSummary, to: number) =>
    run(actions.move(work.id, to), `Could not move ${work.title}.`);
  return (
    <div className="flex flex-col gap-1.5">
      {next && !(next.held && queued.has(next.workId)) ? (
        <section>
          <ListHeading>Next in {next.series.name}</ListHeading>
          <NextRow next={next} actions={actions} run={run} />
        </section>
      ) : null}
      <section>
        <ListHeading>Up next</ListHeading>
        {works.length > 0 ? (
          <ol>
            {works.map((work, index) => (
              <li
                key={work.id}
                className={cn("flex items-center gap-1 py-1.75", playerLine)}
                onDragOver={(event) => {
                  if (dragged.current) event.preventDefault();
                }}
                onDrop={(event) => {
                  const id = dragged.current;
                  dragged.current = null;
                  const from = works.find((other) => other.id === id);
                  if (!from || from.id === work.id) return;
                  event.preventDefault();
                  move(from, index);
                }}
              >
                <button
                  type="button"
                  className={cn("group relative mr-2.5 shrink-0 rounded-md", playerFocus)}
                  aria-label={`Play ${work.title} now`}
                  title={`Play ${work.title} now`}
                  onClick={() => run(actions.playNow(work.id), `Could not play ${work.title}.`)}
                >
                  <CoverThumb path={work.cover_path} className="h-14.5 w-14.5" />
                  <span className="absolute inset-0 flex items-center justify-center rounded-md bg-[#040a10]/50 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100">
                    <Play aria-hidden="true" className="h-6 w-6" fill="currentColor" />
                  </span>
                </button>
                <BookLines
                  title={work.title}
                  line={[
                    work.authors,
                    work.length_minutes ? formatDuration(work.length_minutes) : null,
                  ]
                    .filter(Boolean)
                    .join(", ")}
                />
                <PlayerIconButton
                  label={`Take ${work.title} out of Up next`}
                  onClick={() => run(actions.remove(work.id), `Could not take out ${work.title}.`)}
                >
                  <X className="h-4.5 w-4.5" />
                </PlayerIconButton>
                <PlayerIconButton
                  label={index === 0 ? `${work.title} is first` : `Move ${work.title} up`}
                  title="Drag, or press to move up"
                  className="cursor-grab"
                  draggable
                  onDragStart={() => {
                    dragged.current = work.id;
                  }}
                  onDragEnd={() => {
                    dragged.current = null;
                  }}
                  onClick={() => {
                    if (index > 0) move(work, index - 1);
                  }}
                >
                  <GripVertical className="h-5 w-5" />
                </PlayerIconButton>
              </li>
            ))}
          </ol>
        ) : upNext ? (
          <p className={cn("pt-1 pb-2", quiet)}>
            Nothing is waiting. Choose Play next on any book.
          </p>
        ) : null}
      </section>
      <label className="flex min-h-12 cursor-pointer items-center gap-3">
        <input
          type="checkbox"
          className={cn("h-5 w-5 shrink-0 accent-player-accent", playerFocus)}
          checked={settings.goOn}
          onChange={(event) => changePlayerSettings({ goOn: event.target.checked })}
        />
        Go on to the next book when this one ends
      </label>
    </div>
  );
}

/** The next book of the series: put up next when it is here, else sampled or wished for. */
function NextRow({ next, actions, run }: { next: NextInSeries; actions: PlayerActions; run: Run }) {
  return (
    <div className={cn("flex items-center gap-1 py-1.75", playerLine)}>
      <CoverThumb path={next.coverPath} className="mr-2.5 h-14.5 w-14.5" />
      <BookLines title={next.title} line={nextLine(next)} />
      {next.held ? (
        rowOffersPlay(next.held) ? (
          <button
            type="button"
            className={cn(playerButton, "bg-player-text/12")}
            aria-label={`Play ${next.title} next`}
            onClick={() =>
              run(actions.playNext(next.workId), `Could not put ${next.title} up next.`)
            }
          >
            Play next
          </button>
        ) : null
      ) : (
        <>
          <PlayerIconButton
            label={`Play a sample of ${next.title}`}
            title="Play a sample"
            onClick={() => run(actions.sample(next), `There is no sample of ${next.title}.`)}
          >
            <Headphones className="h-5 w-5" />
          </PlayerIconButton>
          <PlayerIconButton
            label={
              next.wished
                ? `${next.title} is on your wishlist`
                : `Add ${next.title} to your wishlist`
            }
            title={next.wished ? "On your wishlist" : "Add to your wishlist"}
            aria-pressed={next.wished}
            disabled={next.wished}
            onClick={() => run(actions.wish(next), `Could not add ${next.title} to your wishlist.`)}
          >
            {next.wished ? <Check className="h-5 w-5" /> : <Bookmark className="h-5 w-5" />}
          </PlayerIconButton>
        </>
      )}
    </div>
  );
}

/**
 * Where the other patrons are, and the switch that hides the listener
 * from them and them from the listener.
 *
 * @param props - What the lists are drawn from; `run` sends the switch.
 */
export function PatronsList({
  state,
  extras,
  actions,
  run,
}: Pick<PlayerListsProps, "state" | "extras" | "actions"> & { run: Run }) {
  const book = extras.patrons;
  const note = useId();
  const [asked, setAsked] = useState<boolean | null>(null);
  if (!book) return <p className={quiet}>Where the others are could not be read.</p>;
  if (!book.enabled) {
    return (
      <p className={quiet}>This library does not show patrons where the others are in a book.</p>
    );
  }
  const sharing = asked ?? book.sharing;
  const heard = heardTo(book, state.positionMs);
  const current = chapterAt(state.chapters, heard === Infinity ? state.positionMs : heard);
  const mine = current >= 0 ? current + 1 : null;
  const line = safeLine(book, heard);
  const groups = [
    ["Ahead of you", book.patrons.filter((one) => beside(one.place, heard) === "ahead")],
    ["Behind you", book.patrons.filter((one) => beside(one.place, heard) === "behind")],
    ["In another edition", book.patrons.filter((one) => beside(one.place, heard) === "elsewhere")],
  ] as const;
  const row = (one: PatronInBook, index: number) => (
    <li
      key={one.patron.user_id ?? index}
      className={cn("flex items-center gap-3 py-2.25", playerLine)}
    >
      <Face one={one} className="h-9.5 w-9.5 text-[1.0625rem]" />
      <span className="flex min-w-0 flex-1 flex-col">
        <b className="truncate text-[1.0625rem]">{patronName(one)}</b>
        <span className={cn("text-[0.9375rem]", quiet)}>{placeText(one.place, mine)}</span>
      </span>
      <span className="max-w-[46%] shrink-0 text-right text-[0.9375rem]">
        {safeWith(one.place, heard)}
      </span>
    </li>
  );
  const group = ([title, patrons]: (typeof groups)[number]) =>
    patrons.length > 0 ? (
      <section key={title}>
        <h3 className={cn("pt-3 pb-1.75 text-[0.9375rem] font-semibold", quiet)}>{title}</h3>
        <ul>{patrons.map(row)}</ul>
      </section>
    ) : null;
  return (
    <div className="flex flex-col gap-3.5 pt-1">
      {sharing && book.patrons.length > 0 ? (
        <>
          {line ? <p>{line}</p> : null}
          <div>
            {group(groups[0])}
            <div className="mt-1 mb-0.5 flex justify-between rounded-lg bg-player-accent/22 px-3 py-2.25 font-semibold shadow-[inset_4px_0_0_var(--color-player-accent)]">
              <span>You</span>
              <span>
                {heard === Infinity
                  ? "Finished it"
                  : mine !== null
                    ? `Chapter ${mine} of ${state.chapters.length}`
                    : formatClock(heard)}
              </span>
            </div>
            {group(groups[1])}
            {group(groups[2])}
          </div>
        </>
      ) : sharing ? (
        <p className={quiet}>Nobody else has started this one.</p>
      ) : null}
      <label className={cn("flex cursor-pointer items-center gap-3.5 pt-3", playerLine)}>
        <span className="flex min-w-0 flex-1 flex-col">
          <b>Share my place too</b>
          <span id={note} className={cn("text-sm", quiet)}>
            {sharing
              ? "Off hides you from them, and them from you"
              : "You are hidden, so their places are hidden too"}
          </span>
        </span>
        <input
          type="checkbox"
          role="switch"
          aria-label="Share my place too"
          aria-describedby={note}
          checked={sharing}
          disabled={asked !== null}
          className={cn(
            "relative h-7 w-11.5 shrink-0 cursor-pointer appearance-none rounded-full bg-player-text/30 before:absolute before:top-0.75 before:left-0.75 before:h-5.5 before:w-5.5 before:rounded-full before:bg-player-text before:transition-transform checked:bg-player-accent checked:before:translate-x-4.5",
            playerFocus,
          )}
          onChange={(event) => {
            const on = event.target.checked;
            // Shown at once; the answer that follows is what counts.
            setAsked(on);
            run(
              actions.shareMyPlace(on).finally(() => setAsked(null)),
              "Could not change what the others see.",
            );
          }}
        />
      </label>
    </div>
  );
}

/** The bookmarks, each with its note to change in place. */
function Bookmarks({ player, state, onMark, run }: PlayerListsProps & { run: Run }) {
  return (
    <div className="flex flex-col">
      {state.bookmarks.length === 0 ? (
        <p className={cn("pb-1", quiet)}>No bookmarks yet. Add one to come back to this place.</p>
      ) : (
        <ul>
          {state.bookmarks.map((mark) => {
            const at = formatClock(mark.position_ms);
            const chapter = state.chapters[chapterAt(state.chapters, mark.position_ms)]?.title;
            return (
              <li key={mark.id} className={cn("flex items-center gap-1 py-1.5", playerLine)}>
                <button
                  type="button"
                  className={cn(playerButton, "px-2.5 tabular-nums")}
                  aria-label={`Go to ${at}${mark.title ? `, ${mark.title}` : ""}`}
                  onClick={() => player.jump(mark.position_ms, "bookmark")}
                >
                  {at}
                </button>
                <span className="flex min-w-0 flex-1 flex-col">
                  <NoteField
                    key={mark.title}
                    note={mark.title}
                    label={`Note for the bookmark at ${at}`}
                    onSave={(note) =>
                      run(player.editBookmark(mark.id, note), "Could not change the note.")
                    }
                  />
                  {chapter ? (
                    <span className={cn("truncate text-sm", quiet)}>{chapter}</span>
                  ) : null}
                </span>
                <PlayerIconButton
                  label={`Remove the bookmark at ${at}`}
                  onClick={() =>
                    run(player.removeBookmark(mark.id), "Could not remove the bookmark.")
                  }
                >
                  <X className="h-4.5 w-4.5" />
                </PlayerIconButton>
              </li>
            );
          })}
        </ul>
      )}
      <button
        type="button"
        className={cn(playerButton, "mt-2 self-start bg-player-text/12")}
        onClick={onMark}
      >
        <Bookmark aria-hidden="true" className="h-4.5 w-4.5" />
        Bookmark this place
      </button>
    </div>
  );
}

/** A bookmark's note, saved when the listener leaves it or presses Enter. */
function NoteField({
  note,
  label,
  onSave,
}: {
  note: string;
  label: string;
  onSave: (note: string) => void;
}) {
  const [text, setText] = useState(note);
  const dropped = useRef(false);
  return (
    <span className="flex items-center gap-1.5">
      <input
        value={text}
        aria-label={label}
        placeholder="Add a note"
        maxLength={200}
        className={cn(
          "peer h-8 min-w-0 flex-1 rounded-sm bg-transparent text-[1.0625rem] text-ellipsis text-player-text placeholder:text-player-dim",
          playerFocus,
        )}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") event.currentTarget.blur();
          if (event.key === "Escape" && text !== note) {
            // Takes the change back; the player stays open.
            event.stopPropagation();
            dropped.current = true;
            setText(note);
            event.currentTarget.blur();
          }
        }}
        onBlur={() => {
          const wanted = text.trim();
          if (!dropped.current && wanted !== note) onSave(wanted);
          dropped.current = false;
        }}
      />
      <Pencil
        aria-hidden="true"
        className="h-3.5 w-3.5 shrink-0 text-player-dim peer-focus:invisible"
      />
    </span>
  );
}

/** Where the listener was before: in this visit, and in earlier sittings. */
function History({ player, state, extras }: PlayerListsProps) {
  const rows = historyRows(state.earlier, extras.heard, extras.today);
  if (rows.length === 0) {
    return <p className={quiet}>Places you leave or stop at are listed here.</p>;
  }
  return (
    <div className="flex flex-col">
      <p className={cn("pb-2.5", quiet)}>Lost your place? Press where you were.</p>
      <ul>
        {rows.map((row) => {
          const chapter = state.chapters[chapterAt(state.chapters, row.positionMs)]?.title;
          return (
            <li key={row.key} className={playerLine}>
              <button
                type="button"
                className={wideRow}
                onClick={() => player.jump(row.positionMs, "history")}
              >
                <span className="sr-only">Go to</span>
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate">{chapter ?? "In the book"}</span>
                  <span className={cn("text-sm", quiet)}>{row.words}</span>
                </span>
                <span className="shrink-0 tabular-nums">{formatClock(row.positionMs)}</span>
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
