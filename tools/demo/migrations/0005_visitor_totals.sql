-- How many demos started per UTC day from each country and in each browser
-- language (tools/demo/src/visitor-totals.ts), to decide which languages to
-- translate first. Totals only: no row names or belongs to a visitor, and
-- the two kinds are counted apart, so no row pairs a country with a
-- language.
CREATE TABLE visitor_totals (
  -- UTC day, "YYYY-MM-DD".
  day TEXT NOT NULL,
  -- What is counted: country or language.
  kind TEXT NOT NULL CHECK (kind IN ('country', 'language')),
  -- Country code ("XX" unknown, "T1" Tor) or language ("und" unknown).
  value TEXT NOT NULL,
  -- Demos started that day.
  count INTEGER NOT NULL,
  PRIMARY KEY (day, kind, value)
);
