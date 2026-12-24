import { CoverThumb } from "@/components/CoverThumb";
import { editionCoverUrl, type CoverSize, type WorkSummary } from "@/lib/api";

/**
 * A library work's cover, filling its frame: the storefront's cover through
 * the daemon's cache first (already sized and cached by the browser), then
 * the file beside the acquired cover edition, then the Bookclerk mark.
 *
 * @param props - The work, and the size to load.
 */
export function WorkCover({ work, size = 128 }: { work: WorkSummary; size?: CoverSize }) {
  return (
    <CoverThumb
      path={work.cover_path}
      size={size}
      sources={
        work.cover_edition_id && work.acquire_status === "acquired"
          ? [editionCoverUrl(work.cover_edition_id)]
          : []
      }
      sourcesLast
      className="h-full w-full rounded-none bg-transparent shadow-none"
    />
  );
}
