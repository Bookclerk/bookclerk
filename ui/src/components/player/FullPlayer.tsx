/**
 * The full player: the whole screen for the book, over its cover, with
 * the lists beside it where there is room and over it where there is not.
 */
import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  Bookmark,
  BookOpen,
  Check,
  ChevronDown,
  List,
  ListMusic,
  MoreHorizontal,
  SkipBack,
  SkipForward,
  Timer,
  Undo2,
} from "lucide-react";
import { CoverThumb } from "@/components/CoverThumb";
import { VolumeSlider } from "@/components/player/MiniPlayer";
import { PlayButton, PlayerIconButton, SampleByline, SkipButton } from "@/components/player/parts";
import { playerButton, playerButtonLit, playerFocus } from "@/components/player/playerClasses";
import { PlayerLists } from "@/components/player/PlayerLists";
import { PlayerPopover } from "@/components/player/PlayerPopover";
import { PlayerTimeline } from "@/components/player/PlayerTimeline";
import { BookmarkTool, MoreMenu, SleepTool, SpeedTool } from "@/components/player/PlayerTools";
import { coverSrc, userFacingApiError } from "@/lib/api";
import type { BookRoute, BookSeed } from "@/lib/bookRoute";
import { heardTo, safeLine } from "@/lib/patronPlaces";
import type { Player, PlayerState } from "@/lib/player";
import type { PlayerList, PlayerView } from "@/lib/playerAddress";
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
import { languageName } from "@/lib/recording";
import type { SamplePlayer, SampleState } from "@/lib/samplePlayer";
import { tabLoopTarget } from "@/lib/tabLoop";
import { cn } from "@/lib/utils";

/** A panel over the full player. */
type Panel = "speed" | "timer" | "mark" | "more" | null;

/** What each panel is called. */
const PANEL_NAMES: Record<NonNullable<Panel>, string> = {
  speed: "Speed",
  timer: "Sleep timer",
  mark: "Add a bookmark",
  more: "More",
};

/**
 * The screen the full player takes: the blurred cover, the buttons at the
 * top, and the keyboard, which stays inside until it closes and then goes
 * back to what opened it.
 *
 * @param props - `title` names it; `onMore` opens the menu, when there is
 *   one; `over` is what stands over it.
 */
function Screen({
  title,
  coverPath,
  layout,
  menuOpen = false,
  onMore,
  onClose,
  over,
  children,
}: {
  title: string;
  coverPath: string | null;
  layout: PlayerLayout;
  menuOpen?: boolean;
  onMore?: () => void;
  onClose: () => void;
  over?: ReactNode;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const opener = document.activeElement;
    ref.current?.focus({ preventScroll: true });
    return () => {
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, []);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
      if (event.key !== "Tab") return;
      // Tab goes round the player and never to the page under it.
      const next = ref.current && tabLoopTarget(ref.current, event.shiftKey);
      if (next) {
        event.preventDefault();
        next.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  const backdrop = coverSrc(coverPath, 128);
  const short = layout === "short";
  return (
    <div
      ref={ref}
      role="dialog"
      aria-modal="true"
      aria-label={`Now playing: ${title}`}
      tabIndex={-1}
      className="fixed inset-0 z-50 overflow-hidden bg-player text-player-text outline-none"
    >
      {backdrop ? (
        <img
          src={backdrop}
          alt=""
          className="absolute inset-0 h-full w-full scale-125 object-cover opacity-35 blur-3xl"
        />
      ) : null}
      <div
        className={cn(
          "absolute inset-0 flex flex-col overflow-y-auto pt-[max(0.625rem,env(safe-area-inset-top))]",
          short
            ? "px-4 pb-2"
            : "px-6.5 pb-[max(1.125rem,env(safe-area-inset-bottom))] sm:px-[4vw] sm:pb-6.5",
        )}
      >
        <div
          className={cn(
            "flex justify-between",
            short ? "pointer-events-none absolute inset-x-3.5 top-1.5 z-10" : "shrink-0",
          )}
        >
          <PlayerIconButton
            label="Close the player"
            className="pointer-events-auto -ml-2.5"
            onClick={onClose}
          >
            <ChevronDown className="h-6 w-6" />
          </PlayerIconButton>
          {onMore ? (
            <PlayerIconButton
              label="More"
              className="pointer-events-auto -mr-2.5"
              aria-haspopup="dialog"
              aria-expanded={menuOpen}
              onClick={onMore}
            >
              <MoreHorizontal className="h-6 w-6" />
            </PlayerIconButton>
          ) : null}
        </div>
        <div className="flex min-h-0 flex-1 justify-center gap-22 [align-items:safe_center]">
          {children}
        </div>
      </div>
      {over}
    </div>
  );
}

/** How the controls stand on each kind of screen. */
const STAGE: Record<PlayerLayout, string> = {
  phone: "flex h-full w-full flex-col gap-4",
  medium: "flex h-full w-[min(100%,32.5rem)] flex-col gap-4.5",
  wide: "flex h-full w-[clamp(26.25rem,34vw,35rem)] shrink-0 flex-col gap-4.5",
  short:
    "grid w-full max-w-215 grid-cols-[auto_minmax(0,1fr)] content-center items-center gap-x-9 gap-y-1 px-10 min-[48rem]:gap-y-2",
};

/**
 * The cover's size on each kind of screen. Under one another, the cover is
 * what gives way, so the controls under it always show.
 */
const COVER: Record<PlayerLayout, string> = {
  phone: "aspect-square h-auto min-h-16 w-auto shrink basis-[min(76vw,38dvh)]",
  medium: "aspect-square h-auto min-h-16 w-auto shrink basis-[min(26rem,40dvh)]",
  wide: "aspect-square h-auto min-h-16 w-auto shrink basis-[min(26rem,40dvh)]",
  short: "row-span-4 h-[min(36vw,68dvh)] w-[min(36vw,68dvh)]",
};

/**
 * The cover with the title beside or under it.
 *
 * @param props - What to show; `children` stand under the title.
 */
function Heading({
  title,
  coverPath,
  layout,
  children,
}: {
  title: string;
  coverPath: string | null;
  layout: PlayerLayout;
  children: ReactNode;
}) {
  return (
    <>
      <CoverThumb
        path={coverPath}
        className={cn("self-center rounded-xl shadow-2xl", COVER[layout])}
      />
      <div className="flex min-w-0 flex-col items-center gap-0.5 text-center">
        <h2
          className={cn(
            "font-display leading-tight font-semibold text-balance",
            layout === "short"
              ? "line-clamp-2 text-[1.375rem]"
              : "text-[1.5625rem] sm:text-[1.6875rem]",
          )}
        >
          {title}
        </h2>
        {children}
      </div>
    </>
  );
}

/** The times under the timeline. */
function Times({ into, middle, left }: { into: string; middle: string; left: string }) {
  return (
    <div className="grid grid-cols-[1fr_auto_1fr] gap-2.5 text-[0.9375rem] text-player-dim tabular-nums">
      <span>{into}</span>
      <span className="text-player-text">{middle}</span>
      <span className="text-right">{left}</span>
    </div>
  );
}

/** What the full player is drawn from. */
export interface FullPlayerProps {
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
  /** Which list shows, and whether over the controls on a small screen. */
  view: PlayerView;
  /** Shows another list; `null` puts the list over the controls away. */
  onList: (list: PlayerList | null) => void;
  /** Goes back to the page. */
  onClose: () => void;
}

/**
 * Words for a place that did not carry over to another language.
 *
 * @param state - The player's state.
 * @returns The words; `null` when there is nothing to say.
 */
function movedWords(state: Pick<PlayerState, "movedFrom" | "language">): string | null {
  if (state.movedFrom === null || !state.language) return null;
  const now = languageName(state.language);
  return state.movedFrom
    ? `${now} starts from the beginning: its chapters don't line up with ${languageName(state.movedFrom)}, where you were.`
    : `${now} starts from the beginning: your place was saved in another reading.`;
}

/**
 * What is being said, where the book has captions and the listener wants
 * them. It keeps room for two lines, so the controls stay where they are
 * as captions come and go. It is not announced: it says what the audio
 * says.
 *
 * @param props - The caption's `lines`, `null` between captions; `short`
 *   on a screen where it stands under the controls.
 */
function Caption({ lines, short }: { lines: string[] | null; short: boolean }) {
  return (
    <p
      data-captions=""
      className={cn(
        "flex min-h-13 flex-col items-center justify-center text-center text-[1.0625rem] leading-6 text-balance",
        short && "order-last col-span-2",
      )}
    >
      {(lines ?? []).map((line, at) => (
        <span key={at}>{line}</span>
      ))}
    </p>
  );
}

/**
 * The full player with a book.
 *
 * @param props - What it is drawn from.
 * @returns The player, or nothing with no book loaded.
 */
export function FullPlayer(props: FullPlayerProps) {
  const { player, state, settings, extras, actions, layout, view, onList, onClose } = props;
  const [panel, setPanel] = useState<Panel>(null);
  const [markAt, setMarkAt] = useState(0);
  const [failure, setFailure] = useState<string | null>(null);
  const target = state.target;
  if (!target) return null;
  const wide = layout === "wide";
  const short = layout === "short";
  const phone = layout === "phone";
  const now = playerNow(state, settings.timeline);
  const sleeps = player.sleepRemainingMs();
  const sleepLeft = sleeps === null ? null : formatClock(sleeps);
  const next = nextChapterStart(state.chapters, state.positionMs);
  const closePanel = () => setPanel(null);
  const mark = () => {
    setMarkAt(state.positionMs);
    setPanel("mark");
  };
  const patrons = extras.patrons;
  const safe =
    patrons && patrons.patrons.length > 0
      ? safeLine(patrons, heardTo(patrons, state.positionMs))
      : null;
  const moved = movedWords(state);
  const error = state.error ?? failure;
  const sheet = !wide && view.listOpen;

  const dock: {
    key: string;
    name: string;
    label: string;
    shown: ReactNode;
    lit: boolean;
    go: () => void;
  }[] = [
    {
      key: "speed",
      name: "Speed",
      label: `${speedLabel(state.speed)} Speed`,
      shown: <b className="text-lg tabular-nums">{speedLabel(state.speed)}</b>,
      lit: panel === "speed",
      go: () => setPanel(panel === "speed" ? null : "speed"),
    },
    {
      key: "timer",
      name: sleepLeft ?? "Timer",
      label: sleepLeft ? `Sleep timer, ${sleepLeft} left` : "Sleep timer",
      shown: <Timer className="h-5.5 w-5.5" />,
      lit: panel === "timer" || sleepLeft !== null,
      go: () => setPanel(panel === "timer" ? null : "timer"),
    },
    {
      key: "mark",
      name: "Bookmark",
      label: "Bookmark this place",
      shown: <Bookmark className="h-5.5 w-5.5" />,
      lit: panel === "mark",
      go: mark,
    },
    {
      key: "up-next",
      name: "Up next",
      label: "Up next",
      shown: <ListMusic className="h-5.5 w-5.5" />,
      lit: false,
      go: () => onList("up-next"),
    },
  ];

  const lists = (
    <PlayerLists
      list={view.list}
      onList={onList}
      player={player}
      state={state}
      settings={settings}
      extras={extras}
      actions={actions}
      onMark={mark}
    />
  );

  return (
    <Screen
      title={target.title}
      coverPath={target.coverPath}
      layout={layout}
      menuOpen={panel === "more"}
      onMore={() => setPanel(panel === "more" ? null : "more")}
      onClose={onClose}
      over={
        <>
          {sheet ? (
            <PlayerPopover
              label={target.title}
              shade
              className={cn(
                "gap-3.5 bg-player-bar pt-3.5 pb-0",
                short
                  ? "inset-y-0 right-0 w-[min(27.5rem,62%)] rounded-none rounded-l-2xl"
                  : phone
                    ? "inset-x-0 top-16 bottom-0 rounded-b-none"
                    : "inset-x-[max(0px,calc(50%-20rem))] top-[34%] bottom-0 rounded-b-none",
                "overflow-hidden",
              )}
              onClose={() => onList(null)}
            >
              <div className="flex shrink-0 items-center gap-3">
                <CoverThumb path={target.coverPath} className="h-12 w-12" />
                <span className="flex min-w-0 flex-1 flex-col">
                  <b className="truncate text-[1.0625rem]">{target.title}</b>
                  <span className="truncate text-[0.9375rem] text-player-dim">{now.bookLeft}</span>
                </span>
                <PlayButton
                  status={state.status}
                  onToggle={() => player.toggle()}
                  iconClassName="h-5 w-5"
                />
                <PlayerIconButton
                  label="Close the list"
                  className="-mr-2"
                  onClick={() => onList(null)}
                >
                  <ChevronDown className="h-5.5 w-5.5" />
                </PlayerIconButton>
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto pb-5">{lists}</div>
            </PlayerPopover>
          ) : null}
          {panel ? (
            <PlayerPopover
              key={panel}
              label={PANEL_NAMES[panel]}
              shade={phone}
              className={panelPlace(panel, layout)}
              onClose={closePanel}
            >
              {panel === "speed" ? <SpeedTool player={player} state={state} /> : null}
              {panel === "timer" ? (
                <SleepTool player={player} state={state} onClose={closePanel} />
              ) : null}
              {panel === "mark" ? (
                <BookmarkTool
                  player={player}
                  state={state}
                  at={markAt}
                  short={short}
                  onDone={(saved) => {
                    setPanel(null);
                    // The new bookmark shows at once where the lists stand
                    // beside the controls, and covers nothing elsewhere.
                    if (saved && wide) onList("bookmarks");
                  }}
                />
              ) : null}
              {panel === "more" ? (
                <MoreMenu
                  player={player}
                  state={state}
                  settings={settings}
                  extras={extras}
                  actions={actions}
                  onClose={closePanel}
                  onFailed={setFailure}
                  onList={(list) => {
                    setPanel(null);
                    onList(list);
                  }}
                />
              ) : null}
            </PlayerPopover>
          ) : null}
        </>
      }
    >
      <div
        className={cn(STAGE[layout], "my-auto [justify-content:safe_center] *:not-first:shrink-0")}
      >
        <Heading title={target.title} coverPath={target.coverPath} layout={layout}>
          {now.chapterTitle !== null ? (
            <button
              type="button"
              title="Chapters"
              className={cn(
                playerButton,
                "max-w-full text-[1.0625rem] font-normal",
                short && "min-h-9",
              )}
              onClick={() => onList("chapters")}
            >
              <List aria-hidden="true" className="h-4.5 w-4.5 shrink-0" />
              <span className="truncate">{now.chapterTitle}</span>
            </button>
          ) : target.authors ? (
            <p className="text-[1.0625rem] text-player-dim">{target.authors}</p>
          ) : null}
        </Heading>
        {state.captionsOn && state.captioned ? (
          <Caption lines={state.caption} short={short} />
        ) : null}
        <div className="flex min-w-0 flex-col gap-1">
          <PlayerTimeline
            player={player}
            state={state}
            now={now}
            patrons={patrons}
            onPatrons={() => onList("patrons")}
          />
          <Times into={now.into} middle={now.middle} left={now.left} />
          {safe && !short ? (
            <button
              type="button"
              className={cn(
                playerButton,
                "mt-0.5 max-w-full self-center font-normal [@media(max-height:44rem)]:hidden",
              )}
              onClick={() => onList("patrons")}
            >
              <span className="truncate">{safe}</span>
            </button>
          ) : null}
        </div>
        <div className={cn("flex items-center justify-center", phone ? "gap-2" : "gap-4")}>
          {state.chapters.length > 0 ? (
            <PlayerIconButton
              label="Previous chapter"
              onClick={() =>
                player.jump(previousChapterStart(state.chapters, state.positionMs), "chapter")
              }
            >
              <SkipBack className="h-6 w-6" fill="currentColor" />
            </PlayerIconButton>
          ) : null}
          <SkipButton back large seconds={settings.skipSeconds} onSkip={(ms) => player.skip(ms)} />
          <PlayButton
            status={state.status}
            onToggle={() => player.toggle()}
            className={short ? "h-15 w-15" : "h-19 w-19"}
            iconClassName="h-8.5 w-8.5"
          />
          <SkipButton large seconds={settings.skipSeconds} onSkip={(ms) => player.skip(ms)} />
          {state.chapters.length > 0 ? (
            <PlayerIconButton
              label="Next chapter"
              disabled={next === null}
              onClick={() => {
                if (next !== null) player.jump(next, "chapter");
              }}
            >
              <SkipForward className="h-6 w-6" fill="currentColor" />
            </PlayerIconButton>
          ) : null}
        </div>
        {moved || state.finished || error || (state.jumpedFrom !== null && !short) ? (
          <div
            className={cn(
              "flex flex-col items-center gap-2 text-center",
              short && "order-last col-span-2",
            )}
          >
            {state.jumpedFrom !== null && !short ? (
              <button
                type="button"
                className={cn(playerButton, "bg-player-text/14")}
                onClick={() => player.goBack()}
              >
                <Undo2 aria-hidden="true" className="h-4.5 w-4.5" />
                Back to {formatClock(state.jumpedFrom)}
              </button>
            ) : null}
            {moved ? (
              <p role="status" className="text-player-dim">
                {moved}
              </p>
            ) : null}
            {state.finished ? (
              <p role="status" className="font-medium">
                You finished this book.
              </p>
            ) : null}
            {error ? (
              <p role="alert" className="font-medium text-player-accent">
                {error}
              </p>
            ) : null}
          </div>
        ) : null}
        <div className="flex gap-1 rounded-2xl bg-player-text/10 p-1.25">
          {dock.map((tool) => (
            <button
              key={tool.key}
              type="button"
              aria-label={tool.label}
              title={tool.label}
              className={cn(
                "flex min-w-0 flex-1 flex-col items-center gap-px rounded-xl px-0.5 text-sm font-semibold whitespace-nowrap tabular-nums hover:bg-player-text/10",
                short ? "min-h-11 justify-center py-1" : "min-h-14.5 pt-1.75 pb-1.5",
                playerFocus,
                tool.lit && "bg-player-text/16",
              )}
              onClick={tool.go}
            >
              <span className="flex h-6.5 items-center justify-center">{tool.shown}</span>
              {short ? null : <span>{tool.name}</span>}
            </button>
          ))}
        </div>
        {phone || short || !player.hasVolume ? null : (
          <VolumeSlider
            player={player}
            volume={state.volume}
            className="gap-3 [@media(max-height:50rem)]:hidden"
          />
        )}
      </div>
      {wide ? (
        <div className="my-auto h-[min(100%,47.5rem)] w-[clamp(24rem,32vw,34rem)] overflow-y-auto pr-1 [scrollbar-color:rgb(251_247_238/0.3)_transparent] [scrollbar-width:thin]">
          {lists}
        </div>
      ) : null}
    </Screen>
  );
}

/**
 * Where a panel opens over the full player.
 *
 * @param panel - Which panel.
 * @param layout - The kind of screen.
 * @returns Its classes.
 */
function panelPlace(panel: NonNullable<Panel>, layout: PlayerLayout): string {
  if (layout === "short") {
    return "inset-y-0 right-0 w-[min(27.5rem,62%)] rounded-none rounded-l-2xl";
  }
  const tall = "max-h-[calc(100dvh-5rem)]";
  if (panel === "more") {
    return cn("top-15 right-3.5 w-85 max-w-[calc(100vw-1.75rem)] px-3 py-2 sm:right-[4vw]", tall);
  }
  if (layout === "phone") {
    return cn("inset-x-3.5", panel === "mark" ? "top-16" : "bottom-28", tall);
  }
  if (layout === "medium") {
    return panel === "mark"
      ? "top-[22%] left-[calc(50%-13.125rem)] w-105"
      : "bottom-37 left-[calc(50%-11.75rem)] w-94";
  }
  return cn(
    "bottom-42",
    panel === "mark" ? "left-[calc(50%-29rem)] w-105" : "left-[calc(50%-27.5rem)] w-94",
  );
}

/**
 * The full player with a sample: what the title costs, the wishlist and
 * the book's page instead of the listening tools.
 *
 * @param props - `sample` takes the controls' commands, `state` is what
 *   they show, and `onBook` opens the book's page.
 * @returns The player, or nothing with no sample loaded.
 */
export function FullSample({
  sample,
  state,
  skipSeconds,
  layout,
  onBook,
  onClose,
}: {
  sample: Pick<SamplePlayer, "seek" | "skip" | "toggle">;
  state: SampleState;
  skipSeconds: number;
  layout: PlayerLayout;
  onBook: (book: BookRoute, seed?: BookSeed) => void;
  onClose: () => void;
}) {
  const target = state.target;
  // The title just wished for, so another sample starts afresh.
  const [wishedKey, setWishedKey] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  if (!target) return null;
  const shown = { ...state, chapters: [], bookmarks: [], speed: 1 };
  const now = playerNow(shown, "book");
  const { book, offer } = target;
  const wished = offer?.wished === true || wishedKey === target.key;
  const error = state.error ?? failure;
  const offerButton = "min-h-13 flex-1 text-[1.0625rem]";

  /** Adds the title to the wishlist. */
  async function wish(ask: () => Promise<void>, key: string) {
    setBusy(true);
    setFailure(null);
    try {
      await ask();
      setWishedKey(key);
    } catch (err) {
      setFailure(userFacingApiError(err, "Could not add it to your wishlist."));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Screen title={target.title} coverPath={target.coverPath} layout={layout} onClose={onClose}>
      <div
        className={cn(STAGE[layout], "my-auto [justify-content:safe_center] *:not-first:shrink-0")}
      >
        <Heading title={target.title} coverPath={target.coverPath} layout={layout}>
          <p className="text-[1.0625rem] text-balance text-player-dim">
            <SampleByline wrap target={target} />
          </p>
        </Heading>
        <div className="flex min-w-0 flex-col gap-1">
          <PlayerTimeline player={{ jump: (ms) => sample.seek(ms) }} state={shown} now={now} />
          <Times
            into={now.into}
            middle={state.status === "loading" ? "Loading the sample…" : ""}
            left={now.left}
          />
        </div>
        <div className="flex items-center justify-center gap-4">
          <SkipButton back large seconds={skipSeconds} onSkip={(ms) => sample.skip(ms)} />
          <PlayButton
            status={state.status}
            onToggle={() => sample.toggle()}
            className={layout === "short" ? "h-15 w-15" : "h-19 w-19"}
            iconClassName="h-8.5 w-8.5"
          />
          <SkipButton large seconds={skipSeconds} onSkip={(ms) => sample.skip(ms)} />
        </div>
        {error ? (
          <p role="alert" className="col-start-2 text-center font-medium text-player-accent">
            {error}
          </p>
        ) : null}
        {offer && (offer.price || wished || offer.wish) ? (
          <div className="col-start-2 flex gap-2.5">
            {offer.price ? (
              <a
                href={offer.price.url}
                target="_blank"
                rel="noreferrer"
                className={cn(playerButton, playerButtonLit, offerButton)}
              >
                {offer.price.label}
              </a>
            ) : null}
            {wished || offer.wish ? (
              <button
                type="button"
                aria-pressed={wished}
                disabled={busy || wished}
                className={cn(playerButton, offerButton, "bg-player-text/14 disabled:opacity-100")}
                onClick={() => {
                  if (offer.wish) void wish(offer.wish, target.key);
                }}
              >
                {wished ? (
                  <Check aria-hidden="true" className="h-5 w-5" />
                ) : (
                  <Bookmark aria-hidden="true" className="h-5 w-5" />
                )}
                {wished ? "On your wishlist" : "Add to wishlist"}
              </button>
            ) : null}
          </div>
        ) : null}
        {book ? (
          <button
            type="button"
            className={cn(playerButton, "col-start-2")}
            onClick={() => onBook(book, target.seed)}
          >
            <BookOpen aria-hidden="true" className="h-5 w-5" />
            Book details
          </button>
        ) : null}
      </div>
    </Screen>
  );
}
