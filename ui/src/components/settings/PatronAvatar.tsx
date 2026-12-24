import { X } from "lucide-react";
import { UserAvatar } from "@/components/UserAvatar";
import { WaveformThrobber } from "@/components/WaveformThrobber";
import type { ListedUser } from "@/lib/api";
import { presenceKind, presenceLabel } from "@/lib/patrons";
import { userDisplayLabel } from "@/lib/userLabel";
import { cn } from "@/lib/utils";

/**
 * Avatar corner badge: dashed invite, grey offline, orange idle, teal active,
 * waveform when playing, red X when disabled.
 *
 * @param props - listed user and optional size for the list vs detail avatar.
 */
function PresenceBadge({ user, size = "sm" }: { user: ListedUser; size?: "sm" | "md" }) {
  const kind = presenceKind(user);
  const label = presenceLabel(user);
  if (kind === "disabled") {
    return (
      <span
        className="absolute -bottom-0.5 -right-0.5 flex items-center justify-center rounded-full bg-paper"
        role="img"
        title={label}
        aria-label={label}
      >
        <X
          className={cn("text-brick-text", size === "md" ? "h-3.5 w-3.5" : "h-3 w-3")}
          strokeWidth={3}
          aria-hidden
        />
      </span>
    );
  }
  if (kind === "listening") {
    return (
      <span
        className="absolute -bottom-0.5 -right-0.5 flex items-center justify-center rounded-sm bg-paper"
        role="img"
        title={label}
        aria-label={label}
      >
        <WaveformThrobber size="xs" className="text-teal-text" />
      </span>
    );
  }
  if (kind === "invited") {
    return (
      <span
        className={cn(
          "absolute rounded-full border-2 border-dashed border-ink/40 bg-transparent",
          size === "md" ? "bottom-0 right-0 h-3.5 w-3.5" : "bottom-0 right-0 h-3 w-3",
        )}
        role="img"
        title={label}
        aria-label={label}
      />
    );
  }
  return (
    <span
      className={cn(
        "absolute rounded-full border-2 border-paper",
        size === "md" ? "bottom-0.5 right-0.5 h-3 w-3" : "bottom-0 right-0 h-2.5 w-2.5",
        kind === "active" && "bg-teal",
        kind === "idle" && "bg-brick",
        kind === "offline" && "bg-ink/25",
      )}
      role="img"
      title={label}
      aria-label={label}
    />
  );
}

/**
 * A patron's picture with their presence on its corner.
 *
 * @param props - The patron, `large` for the head of their page, and
 *   `cacheKey` to fetch a picture just changed.
 */
export function PatronAvatar({
  user,
  large = false,
  cacheKey,
}: {
  user: ListedUser;
  large?: boolean;
  cacheKey?: number;
}) {
  return (
    <UserAvatar
      userId={user.id}
      label={userDisplayLabel(user)}
      hasAvatar={user.has_avatar}
      avatarSource={user.avatar_source}
      gravatarHash={user.gravatar_hash}
      ssoPictures={user.sso_pictures}
      cacheKey={cacheKey}
      className={large ? "h-19 w-19 text-3xl" : "h-10 w-10 text-base"}
    >
      <PresenceBadge user={user} size={large ? "md" : "sm"} />
    </UserAvatar>
  );
}
