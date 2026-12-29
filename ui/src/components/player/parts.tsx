/**
 * The buttons, faces and rows both players are made of.
 */
import type { ButtonHTMLAttributes, ReactNode } from "react";
import { Pause, Play } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { UserAvatar } from "@/components/UserAvatar";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import type { PatronInBook } from "@/lib/playback";
import { patronName } from "@/lib/patronPlaces";
import type { PlayerState } from "@/lib/player";
import { sampleByline, type SampleTarget } from "@/lib/samplePlayer";
import { playerFocus } from "@/components/player/playerClasses";
import { cn } from "@/lib/utils";

/**
 * A round button with an icon only.
 *
 * @param props - `label` says what it does, to a screen reader and as a
 *   tooltip; the rest goes to the button.
 */
export function PlayerIconButton({
  label,
  className,
  children,
  ...rest
}: { label: string; children: ReactNode } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={cn(
        "inline-flex h-11 w-11 shrink-0 items-center justify-center rounded-full text-player-text transition-colors hover:bg-player-text/10 disabled:opacity-40",
        playerFocus,
        className,
      )}
      {...rest}
    >
      {children}
    </button>
  );
}

/**
 * Who wrote a sampled book and who reads it, and that this is a sample.
 *
 * @param props - The title the sample previews; `wrap` gives long names
 *   the lines they need instead of cutting them short.
 */
export function SampleByline({
  target,
  wrap = false,
}: {
  target: Pick<SampleTarget, "authors" | "narrators">;
  wrap?: boolean;
}) {
  const by = sampleByline(target);
  const badge = <Badge className="shrink-0 bg-player-text/18 text-player-text">Sample</Badge>;
  if (wrap) {
    return (
      <span>
        {by} {badge}
      </span>
    );
  }
  return (
    <span className="flex min-w-0 items-center gap-2">
      {by ? <span className="min-w-0 truncate">{by}</span> : null}
      {badge}
    </span>
  );
}

/**
 * A round arrow with the seconds it moves inside.
 *
 * @param props - `seconds` it moves, and `back` for the one to the left.
 */
function SkipIcon({
  seconds,
  back,
  className,
}: {
  seconds: number;
  back: boolean;
  className: string;
}) {
  return (
    <svg
      aria-hidden="true"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.5}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={className}
    >
      <path
        d={
          back
            ? "M4.2 4.2v4h4M4.6 8.2A8.6 8.6 0 1 1 3.4 12.6"
            : "M19.8 4.2v4h-4M19.4 8.2A8.6 8.6 0 1 0 20.6 12.6"
        }
      />
      <text
        x={12}
        y={15.6}
        textAnchor="middle"
        fontSize={7.6}
        fontWeight={700}
        fill="currentColor"
        stroke="none"
      >
        {seconds}
      </text>
    </svg>
  );
}

/**
 * The button that goes back or forward a little.
 *
 * @param props - `seconds` it moves, `back` for the one to the left,
 *   `onSkip` takes the milliseconds, and `large` for the full player.
 */
export function SkipButton({
  seconds,
  back = false,
  large = false,
  onSkip,
}: {
  seconds: number;
  back?: boolean;
  large?: boolean;
  onSkip: (ms: number) => void;
}) {
  return (
    <PlayerIconButton
      label={`${back ? "Back" : "Forward"} ${seconds} seconds`}
      className={large ? "h-14 w-14" : undefined}
      onClick={() => onSkip(back ? -seconds * 1000 : seconds * 1000)}
    >
      <SkipIcon seconds={seconds} back={back} className={large ? "h-10 w-10" : "h-7.5 w-7.5"} />
    </PlayerIconButton>
  );
}

/**
 * Play, pause, or the throbber while the book loads.
 *
 * @param props - `status` of the player, `onToggle`, and the button's and
 *   icon's sizes.
 */
export function PlayButton({
  status,
  onToggle,
  className,
  iconClassName = "h-6 w-6",
}: {
  status: PlayerState["status"];
  onToggle: () => void;
  className?: string;
  iconClassName?: string;
}) {
  const playing = status === "playing";
  return (
    <PlayerIconButton
      label={playing ? "Pause" : "Play"}
      className={cn("bg-player-text text-player-bar hover:bg-player-text/85", className)}
      onClick={onToggle}
    >
      {status === "loading" ? (
        <WaveformThrobber
          size="sm"
          className={cn("text-brick-text dark:text-brick-on-ink", iconClassName)}
        />
      ) : playing ? (
        <Pause className={iconClassName} fill="currentColor" strokeWidth={0} />
      ) : (
        <Play
          className={cn(iconClassName, "translate-x-px")}
          fill="currentColor"
          strokeWidth={1.5}
        />
      )}
    </PlayerIconButton>
  );
}

/**
 * A patron's picture in a ring.
 *
 * @param props - Whose, and the size.
 */
export function Face({ one, className }: { one: PatronInBook; className?: string }) {
  const { patron } = one;
  return (
    <UserAvatar
      userId={patron.user_id ?? undefined}
      label={patronName(one)}
      hasAvatar={patron.has_avatar}
      avatarSource={patron.avatar_source}
      gravatarHash={patron.gravatar_hash}
      ssoPictures={
        patron.picture_path
          ? [
              {
                identity_id: patron.identity_id ?? 0,
                provider: "sso",
                picture_url: patron.picture_url ?? "",
                picture_path: patron.picture_path,
              },
            ]
          : []
      }
      className={cn("rounded-full border-2 border-player-text", className)}
    />
  );
}
