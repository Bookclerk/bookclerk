/** Strict known-work retrieval metrics. Each row represents one question. */
export function plotScore(ranks: readonly number[]) {
  if (!ranks.length || ranks.some((rank) => !Number.isInteger(rank) || rank < 0))
    throw new Error("Expected one-based ranks or zero for a miss");
  const top = ranks.filter((rank) => rank > 0 && rank <= 5);
  return {
    queries: ranks.length,
    first: top.filter((rank) => rank === 1).length,
    top5: top.length,
    top25: ranks.filter((rank) => rank > 0 && rank <= 25).length,
    mrr5: top.reduce((sum, rank) => sum + 1 / rank, 0) / ranks.length,
  };
}
