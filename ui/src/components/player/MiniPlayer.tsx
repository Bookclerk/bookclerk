/**
 * The small player along the bottom of every page: a timeline from edge to
 * edge, and one row under it with the book, the controls and the tools.
 */
import { useState, type MouseEvent, type ReactNode } from "react";
import {
  AlertCircle,
  Bookmark,
  BookOpen,
  List,
  ListMusic,
  MoreHorizontal,
  SkipBack,
  SkipForward,
  Timer,
  Volume2,
  X,
} from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { PlayButton, PlayerIconButton, SampleByline, SkipButton } from "@/components/player/parts";
import { playerFocus } from "@/components/player/playerClasses";
import { PlayerLists, PatronsList } from "@/components/player/PlayerLists";
import { PlayerPopover } from "@/components/player/PlayerPopover";
import { PlayerTimeline } from "@/components/player/PlayerTimeline";
import {
  BookmarkTool,
  SleepTool,
  SpeedTool,
  ToolHeading,
  ToolsMenu,
  type ToolName,
} from "@/components/player/PlayerTools";
import { userFacingApiError } from "@/lib/api";
import type { BookRoute, BookSeed } from "@/lib/bookRoute";
import type { Player, PlayerState } from "@/lib/player";
import type { PlayerList } from "@/lib/playerAddress";
import type { PlayerActions, PlayerExtras } from "@/lib/playerExtras";
import type { PlayerLayout } from "@/lib/playerLayout";
import { playerNow } from "@/lib/playerNow";
import type { PlayerSettings } from "@/lib/playerSettings";
import {
  formatClock,
  nextChapterStart,
  previousChapterStart,
  speedLabel,
} from "@/lib/playerTimeline";
import type { SamplePlayer, SampleState } from "@/lib/samplePlayer";
import { cn } from "@/lib/utils";

/** What stands over the small player: one of its tools, or the menu of them. */
type Open = ToolName | "tools" | null;

/** A tool's button. */
const toolButton = cn(
  "h-11 min-w-11.5 items-center justify-center rounded-lg px-1.5 font-semibold text-player-text tabular-nums transition-colors hover:bg-player-text/10",
  playerFocus,
);

/** The times beside the controls. */
const time = "hidden min-w-16.5 text-[0.9375rem] text-player-dim tabular-nums min-[80rem]:block";

/** The strip itself. */
const strip = "relative z-10 shrink-0 bg-player-bar text-player-text";

/** The row under the timeline: the controls in the middle once there is room. */
const row =
  "grid cursor-pointer grid-cols-[minmax(0,1fr)_auto_auto] items-center gap-2 px-3.5 pb-2.25 sm:gap-3.5 sm:px-5 min-[80rem]:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] min-[80rem]:gap-5";

/**
 * Opens the full player for a press on the row beside its controls, as a
 * press on the cover and title does. The keyboard has the button around
 * those two.
 *
 * @param onOpen - Opens it.
 * @returns The row's click handler.
 */
function openBeside(onOpen: () => void) {
  return (event: MouseEvent<HTMLElement>) => {
    const pressed = event.target;
    if (pressed instanceof Element && pressed.closest("button, a, label, input")) return;
    onOpen();
  };
}

/**
 * What went wrong, as a line across the top of the row.
 *
 * @param props - `message` in words for the listener.
 */
function StripError({ message }: { message: string }) {
  return (
    <p
      role="alert"
      className="mx-3.5 mb-2 flex items-start gap-2 rounded-lg bg-player-accent/20 px-3 py-1.5 font-medium sm:mx-5"
    >
      <AlertCircle aria-hidden="true" className="mt-1 h-4 w-4 shrink-0 text-player-accent" />
      <span className="min-w-0">{message}</span>
    </p>
  );
}

/**
 * The cover, title and a line under it, which open the full player.
 *
 * @param props - What to show and `onOpen`.
 */
function Playing({
  coverPath,
  title,
  small,
  onOpen,
  children,
}: {
  coverPath: string | null;
  title: string;
  small: boolean;
  onOpen: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      className={cn("flex min-w-0 items-center gap-3.5 rounded-lg text-left", playerFocus)}
      onClick={onOpen}
    >
      <span className="sr-only">Open the player:</span>
      <CoverThumb path={coverPath} className={small ? "h-11.5 w-11.5" : "h-14 w-14"} />
      <span className="flex min-w-0 flex-col">
        <b className="truncate text-[1.0625rem]">{title}</b>
        <span className="truncate text-[0.9375rem] text-player-dim">{children}</span>
      </span>
    </button>
  );
}

/**
 * Where a panel opens over the small player.
 *
 * @param open - Which panel.
 * @param layout - The kind of screen.
 * @returns Its classes.
 */
function panelPlace(open: Open, layout: PlayerLayout): string {
  if (layout === "short")
    return "inset-y-0 right-0 w-[min(27.5rem,62%)] rounded-none rounded-l-2xl";
  if (open === "chapters" || open === "up-next") {
    return "right-4.5 bottom-24.5 w-105 max-h-[min(38.75rem,calc(100dvh-10.5rem))]";
  }
  const right: Partial<Record<NonNullable<Open>, string>> = {
    speed: "min-[80rem]:right-100",
    timer: "min-[80rem]:right-87",
    mark: "min-[80rem]:right-75",
    patrons: "min-[80rem]:right-6",
  };
  return cn(
    "right-4.5 bottom-26 w-94 max-h-[calc(100dvh-8rem)]",
    open ? right[open] : undefined,
    open === "tools" && "p-3",
  );
}

/** What the small player is drawn from. */
export interface MiniPlayerProps {
  /** Takes the controls' commands. */
  player: Player;
  /** What it shows. */
  state: PlayerState;
  /** How the listener set the player. */
  settings: PlayerSettings;
  /** What is loaded around the book. */
  extras: PlayerExtras;
  /** The commands beyond the engine's. */
  actions: PlayerActions;
  /** The kind of screen. */
  layout: PlayerLayout;
  /** Opens the full player, on one of its lists when named. */
  onOpen: (list?: PlayerList) => void;
}

/**
 * The small player with a book.
 *
 * @param props - What it is drawn from.
 * @returns The player, or nothing with no book loaded.
 */
export function MiniPlayer(props: MiniPlayerProps) {
  const { player, state, settings, extras, actions, layout, onOpen } = props;
  const [open, setOpen] = useState<Open>(null);
  const [markAt, setMarkAt] = useState(0);
  const [failure, setFailure] = useState<string | null>(null);
  const target = state.target;
  if (!target) return null;
  const phone = layout === "phone";
  const small = phone || layout === "short";
  const now = playerNow(state, settings.timeline);
  const sleeps = player.sleepRemainingMs();
  const sleepLeft = sleeps === null ? null : formatClock(sleeps);
  const next = nextChapterStart(state.chapters, state.positionMs);
  const close = () => setOpen(null);
  const pick = (tool: Open) => {
    if (tool === "mark") setMarkAt(state.positionMs);
    setFailure(null);
    setOpen((before) => (before === tool ? null : tool));
  };
  const chapter = now.chapterTitle ?? target.authors ?? "";
  const ofBook = now.stretch.chapter === null;

  const tools: [ToolName, string, ReactNode][] = [
    ["speed", `Speed, ${speedLabel(state.speed)}`, speedLabel(state.speed)],
    [
      "timer",
      sleepLeft ? `Sleep timer, ${sleepLeft} left` : "Sleep timer",
      sleepLeft ?? <Timer key="timer" className="h-5.5 w-5.5" />,
    ],
    ["mark", "Add a bookmark", <Bookmark key="mark" className="h-5.5 w-5.5" />],
    ["chapters", "Chapters", <List key="chapters" className="h-5.5 w-5.5" />],
    ["up-next", "Up next", <ListMusic key="up-next" className="h-5.5 w-5.5" />],
  ];
  const lists = { player, state, settings, extras, actions, onMark: () => pick("mark") };

  return (
    <section aria-label="Player" className={strip}>
      <PlayerTimeline
        edge
        player={player}
        state={state}
        now={now}
        patrons={extras.patrons}
        seekable={!phone}
        onPatrons={() => (phone ? onOpen("patrons") : pick("patrons"))}
      />
      {state.error ? <StripError message={state.error} /> : null}
      <div className={row} onClick={openBeside(() => onOpen())}>
        <Playing
          coverPath={target.coverPath}
          title={target.title}
          small={small}
          onOpen={() => onOpen()}
        >
          {chapter}
          {phone || !now.bookLeft ? null : (
            <>
              <span className="min-[80rem]:hidden">, {now.left.replace("−", "")} left</span>
              <span className="hidden min-[80rem]:inline">
                {ofBook && now.chapter !== null
                  ? `, ${now.middle}`
                  : ofBook
                    ? ""
                    : `, ${now.bookLeft} in the book`}
              </span>
            </>
          )}
        </Playing>
        <div className="flex items-center min-[80rem]:gap-1.5">
          <span className={cn(time, "text-right")}>{now.into}</span>
          {phone ? null : (
            <>
              {state.chapters.length > 0 ? (
                <PlayerIconButton
                  label="Previous chapter"
                  className="hidden min-[68.75rem]:inline-flex"
                  onClick={() =>
                    player.jump(previousChapterStart(state.chapters, state.positionMs), "chapter")
                  }
                >
                  <SkipBack className="h-5.5 w-5.5" fill="currentColor" />
                </PlayerIconButton>
              ) : null}
              <SkipButton back seconds={settings.skipSeconds} onSkip={(ms) => player.skip(ms)} />
            </>
          )}
          <PlayButton
            status={state.status}
            onToggle={() => player.toggle()}
            className={small ? undefined : "h-13 w-13"}
          />
          {phone ? null : (
            <>
              <SkipButton seconds={settings.skipSeconds} onSkip={(ms) => player.skip(ms)} />
              {state.chapters.length > 0 ? (
                <PlayerIconButton
                  label="Next chapter"
                  className="hidden min-[68.75rem]:inline-flex"
                  disabled={next === null}
                  onClick={() => {
                    if (next !== null) player.jump(next, "chapter");
                  }}
                >
                  <SkipForward className="h-5.5 w-5.5" fill="currentColor" />
                </PlayerIconButton>
              ) : null}
            </>
          )}
          <span className={time}>{now.left}</span>
        </div>
        <div className="flex items-center justify-end gap-0.5">
          {phone ? null : (
            <>
              {tools.map(([name, label, shown]) => (
                <button
                  key={name}
                  type="button"
                  aria-label={label}
                  title={label}
                  aria-haspopup="dialog"
                  aria-expanded={open === name}
                  className={cn(
                    toolButton,
                    (open === name || (name === "timer" && sleepLeft)) && "bg-player-text/18",
                    // The rest are in the menu where there is no room.
                    name === "mark"
                      ? "inline-flex"
                      : name === "timer" && sleepLeft
                        ? "hidden min-[43.75rem]:inline-flex"
                        : "hidden min-[60rem]:inline-flex",
                  )}
                  onClick={() => pick(name)}
                >
                  {shown}
                </button>
              ))}
              <button
                type="button"
                aria-label="More player tools"
                title="More player tools"
                aria-haspopup="dialog"
                aria-expanded={open === "tools"}
                className={cn(
                  toolButton,
                  "inline-flex min-[60rem]:hidden",
                  open === "tools" && "bg-player-text/18",
                )}
                onClick={() => pick("tools")}
              >
                <MoreHorizontal className="h-5.5 w-5.5" />
              </button>
              {player.hasVolume ? (
                <VolumeSlider
                  player={player}
                  volume={state.volume}
                  className="mx-2 hidden w-25 min-[80rem]:flex"
                />
              ) : null}
            </>
          )}
          <PlayerIconButton label="Stop and close" onClick={() => void player.stop()}>
            <X className="h-5 w-5" />
          </PlayerIconButton>
        </div>
      </div>
      {open && !phone ? (
        <PlayerPopover
          key={open}
          label={PANEL_NAMES[open]}
          className={panelPlace(open, layout)}
          onClose={close}
        >
          {open === "speed" ? <SpeedTool player={player} state={state} /> : null}
          {open === "timer" ? <SleepTool player={player} state={state} onClose={close} /> : null}
          {open === "mark" ? (
            <BookmarkTool
              player={player}
              state={state}
              at={markAt}
              short={layout === "short"}
              onDone={close}
            />
          ) : null}
          {open === "tools" ? (
            <ToolsMenu
              speed={state.speed}
              sleepLeft={sleepLeft}
              patrons={extras.patrons?.patrons.length ?? 0}
              onPick={pick}
            />
          ) : null}
          {open === "patrons" ? (
            <>
              <ToolHeading title="Patrons in this book" />
              {failure ? (
                <p role="alert" className="font-medium text-player-accent">
                  {failure}
                </p>
              ) : null}
              <PatronsList
                state={state}
                extras={extras}
                actions={actions}
                run={(action, words) => {
                  setFailure(null);
                  action.catch((err: unknown) => setFailure(userFacingApiError(err, words)));
                }}
              />
            </>
          ) : null}
          {open === "chapters" || open === "up-next" ? <MiniLists start={open} {...lists} /> : null}
        </PlayerPopover>
      ) : null}
    </section>
  );
}

/** What each panel is called. */
const PANEL_NAMES: Record<NonNullable<Open>, string> = {
  speed: "Speed",
  timer: "Sleep timer",
  mark: "Add a bookmark",
  tools: "Player tools",
  patrons: "Patrons in this book",
  chapters: "Player lists",
  "up-next": "Player lists",
};

/** The lists over the small player, open on the one pressed. */
function MiniLists({
  start,
  ...lists
}: { start: "chapters" | "up-next" } & Omit<Parameters<typeof PlayerLists>[0], "list" | "onList">) {
  const [list, setList] = useState<PlayerList>(start);
  return <PlayerLists list={list} onList={setList} {...lists} />;
}

/**
 * How loud the book is.
 *
 * @param props - The player and its volume, from 0 to 1.
 */
export function VolumeSlider({
  player,
  volume,
  className,
}: {
  player: Pick<Player, "setVolume">;
  volume: number;
  className?: string;
}) {
  return (
    <label className={cn("flex items-center gap-2 text-player-dim", className)}>
      <Volume2 aria-hidden="true" className="h-5 w-5 shrink-0" />
      <input
        type="range"
        min={0}
        max={100}
        value={Math.round(volume * 100)}
        aria-label="Volume"
        className={cn("h-6 min-w-0 flex-1 cursor-pointer accent-player-dim", playerFocus)}
        onChange={(event) => player.setVolume(Number(event.target.value) / 100)}
      />
    </label>
  );
}

/**
 * The small player with a sample: play, skip, the book's page and stop. It
 * has none of the listening tools, and what the book costs is in the full
 * player only, with the way to the book's page on a phone.
 *
 * @param props - `sample` takes the controls' commands, `state` is what
 *   they show, `onOpen` opens the full player and `onBook` the book's page.
 * @returns The player, or nothing with no sample loaded.
 */
export function MiniSample({
  sample,
  state,
  skipSeconds,
  layout,
  onOpen,
  onBook,
}: {
  sample: Pick<SamplePlayer, "seek" | "skip" | "toggle" | "stop">;
  state: SampleState;
  skipSeconds: number;
  layout: PlayerLayout;
  onOpen: () => void;
  onBook: (book: BookRoute, seed?: BookSeed) => void;
}) {
  const target = state.target;
  if (!target) return null;
  const phone = layout === "phone";
  const small = phone || layout === "short";
  const shown = { ...state, chapters: [], bookmarks: [], speed: 1 };
  const now = playerNow(shown, "book");
  const { book } = target;
  return (
    <section aria-label="Sample player" className={strip}>
      <PlayerTimeline
        edge
        player={{ jump: (ms) => sample.seek(ms) }}
        state={shown}
        now={now}
        seekable={!phone}
      />
      {state.error ? <StripError message={state.error} /> : null}
      <div className={row} onClick={openBeside(onOpen)}>
        <Playing coverPath={target.coverPath} title={target.title} small={small} onOpen={onOpen}>
          {state.status === "loading" ? "Loading the sample…" : <SampleByline target={target} />}
        </Playing>
        <div className="flex items-center min-[80rem]:gap-1.5">
          <span className={cn(time, "text-right")}>{now.into}</span>
          {phone ? null : (
            <SkipButton back seconds={skipSeconds} onSkip={(ms) => sample.skip(ms)} />
          )}
          <PlayButton
            status={state.status}
            onToggle={() => sample.toggle()}
            className={small ? undefined : "h-13 w-13"}
          />
          {phone ? null : <SkipButton seconds={skipSeconds} onSkip={(ms) => sample.skip(ms)} />}
          <span className={time}>{now.left}</span>
        </div>
        <div className="flex items-center justify-end gap-0.5">
          {book && !phone ? (
            <button
              type="button"
              aria-label="Book details"
              title="Book details"
              className={cn(toolButton, "inline-flex gap-2 min-[60rem]:px-3")}
              onClick={() => onBook(book, target.seed)}
            >
              <BookOpen aria-hidden="true" className="h-5.5 w-5.5" />
              <span className="hidden min-[60rem]:inline">Book details</span>
            </button>
          ) : null}
          <PlayerIconButton label="Stop the sample" onClick={() => sample.stop()}>
            <X className="h-5 w-5" />
          </PlayerIconButton>
        </div>
      </div>
    </section>
  );
}
