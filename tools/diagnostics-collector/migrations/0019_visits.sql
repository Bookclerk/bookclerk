-- Daily totals of visits to Bookclerk's sites by country and by browser
-- language (visits.ts), to decide which languages to translate first. A
-- visit adds one to its country's row and one to its language's row; no row
-- pairs the two or holds anything else about the visit.

CREATE TABLE visits (
  -- UTC day, YYYY-MM-DD.
  day TEXT NOT NULL,
  -- The site visited: one of VISIT_SITES.
  site TEXT NOT NULL,
  -- What `value` is.
  kind TEXT NOT NULL CHECK (kind IN ('country', 'language')),
  -- A two-character country code, or a language code from countedLanguage().
  value TEXT NOT NULL,
  -- Visits counted.
  count INTEGER NOT NULL,
  PRIMARY KEY (day, site, kind, value)
) WITHOUT ROWID;
