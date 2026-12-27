import { GalleryThumbnails, Rows3 } from "lucide-react";
import type { LayoutOption } from "@/components/LayoutSwitch";
import type { DiscoverLayout } from "@/lib/api";

/** Discover's layouts, in the order the switch shows them. */
export const DISCOVER_LAYOUT_OPTIONS: readonly LayoutOption<DiscoverLayout>[] = [
  { value: "spotlight", label: "Spotlight", icon: GalleryThumbnails },
  { value: "shelves", label: "Shelves", icon: Rows3 },
];
