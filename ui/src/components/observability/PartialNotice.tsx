import { useBranchNames } from "@/components/observability/useStoreRead";
import { Note } from "@/components/settings/rows";
import type { ObservabilityPartialNode } from "@/lib/api";

/** What the store calls branches it could not even list. */
const OTHERS = "*";

/**
 * The branches whose last minutes an answer lacks, with the reasons.
 *
 * @param props - The branches, none of them for a full answer.
 */
export function PartialNotice({ nodes }: { nodes: readonly ObservabilityPartialNode[] }) {
  const names = useBranchNames(nodes.some((node) => node.node !== OTHERS));
  if (!nodes.length) return null;
  const nameOf = (node: ObservabilityPartialNode) =>
    node.node === OTHERS ? "Other branches" : (names.get(node.node) ?? node.node);
  const [first] = nodes;
  return (
    <div role="status">
      <Note tone="warn">
        <p className="font-semibold">
          {nodes.length === 1 && first
            ? `The last few minutes from ${first.node === OTHERS ? "other branches" : nameOf(first)} are missing.`
            : "The last few minutes from some branches are missing."}
        </p>
        <ul className="[overflow-wrap:anywhere]">
          {nodes.map((node) => (
            <li key={node.node}>
              {nameOf(node)}: {node.reason}
            </li>
          ))}
        </ul>
      </Note>
    </div>
  );
}
