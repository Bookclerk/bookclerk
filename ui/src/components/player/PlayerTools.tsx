/**
 * What opens over a player: the speed, the sleep timer, a new bookmark,
 * and the menus.
 */
import { useState, type ReactNode } from "react";
import {
  Activity,
  Bookmark,
  BookOpen,
  Captions,
  Check,
  Globe,
  Library,
  List,
  ListMusic,
  Minus,
  Plus,
  RotateCcw,
  Square,
  Timer,
  Undo2,
  User,
  Users,
} from "lucide-react";
import { PlayerIconButton } from "@/components/player/parts";
import { playerButton, playerButtonLit, playerFocus } from "@/components/player/playerClasses";
import { userFacingApiError } from "@/lib/api";
import type { Player, PlayerState } from "@/lib/player";
import type { PlayerActions, PlayerExtras } from "@/lib/playerExtras";
import {
  SKIP_CHOICES,
  changePlayerSettings,
  type PlayerSettings,
  type SkipSeconds,
} from "@/lib/playerSettings";
import {
  FASTEST,
  SLOWEST,
  SPEEDS,
  SPEED_STEP,
  chapterAt,
  chapterEnd,
  chaptersAhead,
  formatClock,
  formatRemaining,
  speedLabel,
} from "@/lib/playerTimeline";
import { languageName } from "@/lib/recording";
import { cn } from "@/lib/utils";

/** The minutes the sleep timer offers at one press. */
const SLEEP_MINUTES = [5, 10, 15, 30, 45, 60] as const;

/** Longest note a bookmark keeps. */
const LONGEST_NOTE = 200;

/** A dimmed filled button, for a choice that is not the one in use. */
const choice = "bg-player-text/12 px-2 hover:bg-player-text/20";

/**
 * A tool's heading with what it does now beside it.
 *
 * @param props - `title`, and the words `children` beside it.
 */
export function ToolHeading({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="flex items-baseline justify-between gap-3">
      <h3 className="font-display text-xl font-semibold">{title}</h3>
      <span className="text-[0.9375rem] text-player-dim tabular-nums">{children}</span>
    </div>
  );
}

/**
 * Slower, faster, and six speeds at one press.
 *
 * @param props - The player and its state.
 */
export function SpeedTool({
  player,
  state,
}: {
  player: Pick<Player, "setSpeed">;
  state: Pick<PlayerState, "speed" | "positionMs" | "durationMs">;
}) {
  const { speed, positionMs, durationMs } = state;
  return (
    <>
      <ToolHeading title="Speed">
        {durationMs ? `${formatRemaining(durationMs - positionMs, speed)} left` : ""}
      </ToolHeading>
      <div className="flex items-center justify-center gap-4.5">
        <PlayerIconButton
          label="Slower"
          className="bg-player-text/12"
          disabled={speed <= SLOWEST}
          onClick={() => player.setSpeed(speed - SPEED_STEP)}
        >
          <Minus className="h-5 w-5" />
        </PlayerIconButton>
        <output
          aria-live="polite"
          className="min-w-29 text-center font-display text-[2.125rem] leading-tight font-bold tabular-nums"
        >
          {speedLabel(speed)}
        </output>
        <PlayerIconButton
          label="Faster"
          className="bg-player-text/12"
          disabled={speed >= FASTEST}
          onClick={() => player.setSpeed(speed + SPEED_STEP)}
        >
          <Plus className="h-5 w-5" />
        </PlayerIconButton>
      </div>
      <div className="grid grid-cols-3 gap-2">
        {SPEEDS.map((preset) => (
          <button
            key={preset}
            type="button"
            aria-pressed={speed === preset}
            className={cn(playerButton, speed === preset ? playerButtonLit : choice)}
            onClick={() => player.setSpeed(preset)}
          >
            {speedLabel(preset)}
          </button>
        ))}
      </div>
    </>
  );
}

/**
 * The sleep timer: after some chapters, or some minutes.
 *
 * @param props - The player and its state; `onClose` after turning it off.
 */
export function SleepTool({
  player,
  state,
  onClose,
}: {
  player: Pick<Player, "setSleep" | "setSleepAfterChapters" | "sleepRemainingMs">;
  state: Pick<
    PlayerState,
    "chapters" | "positionMs" | "durationMs" | "speed" | "sleepAt" | "sleepChapter"
  >;
  onClose: () => void;
}) {
  const { chapters, positionMs, durationMs, speed, sleepAt, sleepChapter } = state;
  const left = player.sleepRemainingMs();
  const ahead = chaptersAhead(chapters, positionMs, durationMs);
  const byChapter = sleepChapter !== null;
  // The chapters it stops after; one, the chapter playing, until chosen.
  const count = byChapter ? Math.max(1, ahead.filter((index) => index <= sleepChapter).length) : 1;
  const stop = ahead[count - 1] ?? 0;
  const until = Math.max(0, chapterEnd(chapters, stop, durationMs) - positionMs) / speed;
  const name = chapters[stop]?.title ?? "";
  const after = byChapter
    ? count === 1
      ? name
      : `End of ${name}`
    : count === 1
      ? `In ${formatClock(until)}`
      : `End of ${name}, in ${formatClock(until)}`;
  const step = "bg-[#7f8c96]/20 text-inherit hover:bg-[#7f8c96]/40 focus-visible:outline-current";
  return (
    <>
      <ToolHeading title="Sleep timer">
        {left === null ? "" : `Stops in ${formatClock(left)}`}
      </ToolHeading>
      {chapters.length > 0 ? (
        <div
          className={cn(
            "flex items-center gap-1.5 rounded-xl p-1.25",
            byChapter ? "bg-player-text text-player-panel" : "bg-player-text/12",
          )}
        >
          <PlayerIconButton
            label="One chapter fewer"
            className={step}
            disabled={count <= 1}
            onClick={() => player.setSleepAfterChapters(count - 1)}
          >
            <Minus className="h-5 w-5" />
          </PlayerIconButton>
          <button
            type="button"
            aria-pressed={byChapter}
            className={cn(
              "flex min-h-12.5 min-w-0 flex-1 flex-col items-center justify-center rounded-lg text-center",
              playerFocus,
              "focus-visible:outline-current",
            )}
            onClick={() => player.setSleepAfterChapters(count)}
          >
            <span className="text-[1.0625rem] leading-snug font-bold">
              {count === 1 ? "End of this chapter" : `After ${count} chapters`}
            </span>
            <span className="max-w-full truncate text-sm">{after}</span>
          </button>
          <PlayerIconButton
            label="One chapter more"
            className={step}
            disabled={count >= ahead.length}
            onClick={() => player.setSleepAfterChapters(count + 1)}
          >
            <Plus className="h-5 w-5" />
          </PlayerIconButton>
        </div>
      ) : null}
      <div className="grid grid-cols-3 gap-2">
        {SLEEP_MINUTES.map((minutes) => (
          <button
            key={minutes}
            type="button"
            className={cn(playerButton, choice)}
            onClick={() => player.setSleep(minutes)}
          >
            {minutes} min
          </button>
        ))}
      </div>
      {left !== null ? (
        <div className="flex gap-2">
          {sleepAt !== null ? (
            <button
              type="button"
              className={cn(playerButton, "flex-1", choice)}
              onClick={() => player.setSleep(left / 60_000 + 5)}
            >
              5 more minutes
            </button>
          ) : null}
          <button
            type="button"
            className={cn(playerButton, "flex-1")}
            onClick={() => {
              player.setSleep(null);
              onClose();
            }}
          >
            Turn off
          </button>
        </div>
      ) : null}
    </>
  );
}

/**
 * A new bookmark at the place the listener was when they pressed the
 * button: the book plays on while they write, and when another one starts
 * the bookmark still goes into the book, and the language, it was made in.
 *
 * @param props - `at` is that place; `short` keeps the note small;
 *   `onDone` closes it, told whether it was saved.
 */
export function BookmarkTool({
  player,
  state,
  at,
  short = false,
  onDone,
}: {
  player: Pick<Player, "addBookmark">;
  state: Pick<PlayerState, "chapters" | "target" | "language">;
  at: number;
  short?: boolean;
  onDone: (saved: boolean) => void;
}) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [{ editionId, language, chapter }] = useState(() => ({
    editionId: state.target?.editionId,
    language: state.language,
    chapter: state.chapters[chapterAt(state.chapters, at)]?.title,
  }));

  /** Stores it. A failure stays on screen with the note as written. */
  async function save() {
    setBusy(true);
    setFailure(null);
    try {
      // A note is one line: a pasted line break becomes a space.
      await player.addBookmark(note.replace(/\p{Cc}+/gu, " ").trim(), at, editionId, language);
      onDone(true);
    } catch (err) {
      setFailure(userFacingApiError(err, "Could not add the bookmark."));
      setBusy(false);
    }
  }

  return (
    <form
      className="flex flex-col gap-3.5"
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <ToolHeading title="Add a bookmark">{formatClock(at)}</ToolHeading>
      {chapter ? <p className="-mt-2.5 text-player-dim">{chapter}</p> : null}
      <label className="flex flex-col gap-1.5 font-semibold">
        Note (optional)
        <textarea
          value={note}
          onChange={(event) => setNote(event.target.value)}
          onKeyDown={(event) => {
            // The field is only tall so a long note can be read: Enter saves.
            if (event.key === "Enter" && !event.nativeEvent.isComposing) {
              event.preventDefault();
              if (!busy) void save();
            }
          }}
          maxLength={LONGEST_NOTE}
          disabled={busy}
          placeholder="What do you want to remember here?"
          className={cn(
            "w-full resize-none rounded-lg border border-player-text/45 bg-[#040a10]/30 px-3 py-2.5 text-[1.0625rem] font-normal text-player-text placeholder:text-player-dim",
            playerFocus,
            short ? "h-16" : "h-23",
          )}
        />
      </label>
      {failure ? (
        <p role="alert" className="font-medium text-player-accent">
          {failure}
        </p>
      ) : null}
      <div className="flex justify-end gap-2">
        <button type="button" className={playerButton} onClick={() => onDone(false)}>
          Cancel
        </button>
        <button type="submit" disabled={busy} className={cn(playerButton, playerButtonLit, "px-5")}>
          Save bookmark
        </button>
      </div>
    </form>
  );
}

/** A row of a menu. */
const menuRow = cn(
  "flex min-h-12 w-full items-center gap-3.5 rounded-lg px-1.5 text-left text-[1.0625rem] font-medium hover:bg-player-text/10",
  playerFocus,
);

/** A list box at the end of a menu's row. */
const menuSelect = cn(
  "h-10 max-w-1/2 rounded-md bg-player-text/10 px-1.5 text-[0.9375rem] font-semibold text-player-text [&>option]:bg-player-panel",
  playerFocus,
);

/** A tool the small player's menu opens. */
export type ToolName = "speed" | "timer" | "mark" | "chapters" | "up-next" | "patrons";

/**
 * The small player's menu, where there is no room for every button.
 *
 * @param props - `sleepLeft` is the running timer's time; `onPick` opens
 *   one of the tools.
 */
export function ToolsMenu({
  speed,
  sleepLeft,
  patrons,
  onPick,
}: {
  speed: number;
  sleepLeft: string | null;
  patrons: number;
  onPick: (tool: ToolName) => void;
}) {
  const rows: [ToolName, typeof Timer, string, string][] = [
    ["speed", Activity, "Speed", speedLabel(speed)],
    ["timer", Timer, "Sleep timer", sleepLeft ?? ""],
    ["mark", Bookmark, "Add a bookmark", ""],
    ["chapters", List, "Chapters", ""],
    ["up-next", ListMusic, "Up next", ""],
    ["patrons", Users, "Patrons in this book", patrons > 0 ? String(patrons) : ""],
  ];
  return (
    <div className="flex flex-col">
      {rows.map(([name, Icon, label, now]) => (
        <button key={name} type="button" className={menuRow} onClick={() => onPick(name)}>
          <Icon aria-hidden="true" className="h-5 w-5" />
          <span className="flex-1">{label}</span>
          <span className="text-player-dim tabular-nums">{now}</span>
        </button>
      ))}
    </div>
  );
}

/**
 * The full player's menu: the pages the book leads to, how the player
 * behaves, and being done with the book.
 *
 * @param props - `settings` as they are; `onList` opens one of the lists;
 *   `onClose` closes the menu; `onFailed` says what could not be done.
 */
export function MoreMenu({
  player,
  state,
  settings,
  extras,
  actions,
  onList,
  onClose,
  onFailed,
}: {
  player: Pick<Player, "setLanguage" | "setCaptions" | "markFinished" | "stop">;
  state: Pick<
    PlayerState,
    "language" | "languages" | "status" | "target" | "captioned" | "captionsOn"
  >;
  settings: PlayerSettings;
  extras: Pick<PlayerExtras, "series" | "author" | "patrons">;
  actions: Pick<PlayerActions, "openBook" | "openEntity">;
  onList: (list: "history" | "patrons") => void;
  onClose: () => void;
  onFailed: (words: string) => void;
}) {
  const { series, author } = extras;
  const patrons = extras.patrons?.patrons.length ?? 0;
  const rule = <hr className="m-1.5 border-player-text/20" />;
  const workId = state.target?.workId;
  return (
    <div className="flex flex-col">
      {workId ? (
        <button
          type="button"
          className={menuRow}
          onClick={() => actions.openBook({ work: workId })}
        >
          <BookOpen aria-hidden="true" className="h-5 w-5" />
          Go to the book
        </button>
      ) : null}
      {series ? (
        <button
          type="button"
          className={menuRow}
          onClick={() => actions.openEntity("series", series.id)}
        >
          <Library aria-hidden="true" className="h-5 w-5" />
          Go to the series
        </button>
      ) : null}
      {author ? (
        <button
          type="button"
          className={menuRow}
          onClick={() => actions.openEntity("authors", author.id)}
        >
          <User aria-hidden="true" className="h-5 w-5" />
          <span className="min-w-0 truncate">Go to {author.name}</span>
        </button>
      ) : null}
      <button type="button" className={menuRow} onClick={() => onList("history")}>
        <Undo2 aria-hidden="true" className="h-5 w-5" />
        Find an earlier place
      </button>
      <button type="button" className={menuRow} onClick={() => onList("patrons")}>
        <Users aria-hidden="true" className="h-5 w-5" />
        <span className="flex-1">Patrons in this book</span>
        <span className="text-player-dim">{patrons > 0 ? patrons : ""}</span>
      </button>
      {rule}
      {state.languages.length > 1 ? (
        <label className={menuRow}>
          <Globe aria-hidden="true" className="h-5 w-5" />
          <span className="flex-1">Language</span>
          <select
            className={menuSelect}
            value={state.language ?? ""}
            disabled={state.status === "loading"}
            onChange={(event) => void player.setLanguage(event.target.value)}
          >
            {state.languages.map((code) => (
              <option key={code} value={code}>
                {languageName(code)}
              </option>
            ))}
          </select>
        </label>
      ) : null}
      {state.captioned ? (
        <label className={cn(menuRow, "cursor-pointer")}>
          <Captions aria-hidden="true" className="h-5 w-5" />
          <span className="flex-1">Captions</span>
          <input
            type="checkbox"
            className={cn("mr-1.5 h-5 w-5 shrink-0 accent-player-accent", playerFocus)}
            checked={state.captionsOn}
            onChange={(event) => player.setCaptions(event.target.checked)}
          />
        </label>
      ) : null}
      <label className={menuRow}>
        <RotateCcw aria-hidden="true" className="h-5 w-5" />
        <span className="flex-1">Skip by</span>
        <select
          className={menuSelect}
          value={settings.skipSeconds}
          onChange={(event) =>
            // The options are the choices themselves.
            changePlayerSettings({ skipSeconds: Number(event.target.value) as SkipSeconds })
          }
        >
          {SKIP_CHOICES.map((seconds) => (
            <option key={seconds} value={seconds}>
              {seconds} seconds
            </option>
          ))}
        </select>
      </label>
      <label className={menuRow}>
        <Activity aria-hidden="true" className="h-5 w-5" />
        <span className="flex-1">Timeline shows</span>
        <select
          className={menuSelect}
          value={settings.timeline}
          onChange={(event) =>
            changePlayerSettings({ timeline: event.target.value === "book" ? "book" : "chapter" })
          }
        >
          <option value="chapter">This chapter</option>
          <option value="book">Whole book</option>
        </select>
      </label>
      {rule}
      <button
        type="button"
        className={menuRow}
        onClick={() => {
          onClose();
          player
            .markFinished()
            .catch((err: unknown) =>
              onFailed(userFacingApiError(err, "Could not mark it finished.")),
            );
        }}
      >
        <Check aria-hidden="true" className="h-5 w-5" />
        Mark finished
      </button>
      <button
        type="button"
        className={menuRow}
        onClick={() => {
          onClose();
          void player.stop();
        }}
      >
        <Square aria-hidden="true" className="h-5 w-5" />
        Stop and close
      </button>
    </div>
  );
}
