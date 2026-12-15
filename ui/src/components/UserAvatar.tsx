import { useState, type ReactNode } from "react";
import { userAvatarUrl } from "@/lib/api";
import { resolveAvatar, type SsoPicture } from "@/lib/avatar";
import { cn } from "@/lib/utils";

/**
 * Circular avatar: upload, last-used SSO, Gravatar, or monogram fallback.
 *
 * Presence / camera overlays should be passed as `children` so they are not
 * clipped by the image `overflow-hidden`.
 */
export function UserAvatar({
  userId,
  label,
  hasAvatar,
  avatarSource,
  gravatarHash,
  ssoPictures,
  cacheKey,
  className,
  children,
}: {
  userId?: number;
  label: string;
  hasAvatar?: boolean;
  avatarSource?: string | null;
  gravatarHash?: string | null;
  ssoPictures?: SsoPicture[];
  cacheKey?: number;
  className?: string;
  children?: ReactNode;
}) {
  const resolved = resolveAvatar({
    has_avatar: hasAvatar,
    avatar_source: avatarSource,
    gravatar_hash: gravatarHash,
    sso_pictures: ssoPictures,
  });
  const [brokenSrc, setBrokenSrc] = useState<string | null>(null);
  const initial = (label.trim() || "?").charAt(0).toUpperCase();
  let wanted: string | null = null;
  if (resolved.kind === "upload" && userId != null) {
    wanted = userAvatarUrl(userId, cacheKey);
  } else if (resolved.kind === "gravatar" || resolved.kind === "sso") {
    wanted = resolved.src;
  }
  // An image that failed shows the monogram until the avatar changes.
  const src = wanted !== null && wanted !== brokenSrc ? wanted : null;
  return (
    <div className={cn("relative shrink-0", className)}>
      <div className="flex h-full w-full items-center justify-center overflow-hidden rounded-full bg-fold font-semibold text-ink">
        {src ? (
          <img
            src={src}
            alt=""
            referrerPolicy="no-referrer"
            className="h-full w-full object-cover"
            onError={() => setBrokenSrc(src)}
          />
        ) : (
          <span aria-hidden>{initial}</span>
        )}
      </div>
      {children}
    </div>
  );
}
