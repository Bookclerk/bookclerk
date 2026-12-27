// The release state worker.test.ts builds the site for; shared with
// site-build.ts, which runs that build before the tests start.

import type { BuildEnv } from "../build.ts";

/** Release state after two releases: v0.2.0 is the default docs version. */
export const ENV: BuildEnv = {
  SITE_COMMIT: "b6adae4d0123456789abcdef0123456789abcdef",
  SITE_BUILT_ON: "2026-10-23",
  SITE_RELEASE_TAG: "v0.2.0",
  SITE_RELEASE_DATE: "2026-12-01",
  SITE_DOCS_VERSIONS: "v0.2.0 v0.1.0",
};

/** The docs repository's published commits in worker.test.ts: the release's, main's, and main's after another publish. */
export const DOCS_HISTORY: readonly string[] = ["1", "2", "3"].map((digit) => digit.repeat(40));
