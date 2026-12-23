import { LogoTile } from "@/components/LogoTile";
import { storeIconSrc, storeLabel } from "@/lib/catalogTitle";

/**
 * Storefront icon badge for a source id, served from Bookclerk itself, over a
 * monogram when there is none.
 *
 * @param props - Store id and optional className.
 */
export function StoreLogo({ source, className }: { source: string; className?: string }) {
  return (
    <LogoTile sources={[storeIconSrc(source)]} name={storeLabel(source)} className={className} />
  );
}
