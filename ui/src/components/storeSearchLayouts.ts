import { LayoutGrid, List, Table2 } from "lucide-react";
import type { LayoutOption } from "@/components/LayoutSwitch";
import type { StoreSearchLayout } from "@/lib/api";

/** The store search layouts, in the order the switch shows them. */
export const STORE_LAYOUT_OPTIONS: readonly LayoutOption<StoreSearchLayout>[] = [
  { value: "covers", label: "Covers", icon: LayoutGrid },
  { value: "list", label: "List", icon: List },
  { value: "prices", label: "Prices", icon: Table2 },
];
