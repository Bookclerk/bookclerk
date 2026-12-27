-- The issue a closed issue duplicates, so reports of its error signature
-- join that issue instead of the closed one. The sync reads it from GitHub:
-- the issue's own duplicate link, or else the "duplicate of #n" in a comment
-- by whoever closed it. NULL for every other issue.
ALTER TABLE issues ADD COLUMN duplicate_of INTEGER;
