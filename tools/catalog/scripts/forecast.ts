/** Workers Standard, one account with its included allowances, 30 days. CPU inputs are milliseconds per call. */
export function forecast(title: number, records: number, hybrid: number) {
  const publicSearches = 1_000_000 + 5500 * 30;
  const installations = 2500;
  const scenarios = [
    [250, 5],
    [1000, 20],
    [1000, 200],
    [5000, 100],
    [5000, 1000],
  ] as const;
  return scenarios.map(([daily, ranked]) => {
    const searches = ranked * installations * 30 + publicSearches;
    const background = (daily - ranked) * installations * 30;
    const requests = background + searches;
    const requestUSD = (0.3 * Math.max(0, requests - 10_000_000)) / 1_000_000;
    const monthly = (ordinary: number) => {
      const cpu = ordinary * background + hybrid * searches;
      return Number(
        (5 + requestUSD + (0.02 * Math.max(0, cpu - 30_000_000)) / 1_000_000).toFixed(2),
      );
    };
    return {
      daily,
      ranked,
      requests,
      searches,
      allTitlesUSD: monthly(title),
      equalMixUSD: monthly((title + records) / 2),
      allRecordsUSD: monthly(records),
    };
  });
}
