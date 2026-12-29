// Builds the Worker's Wasm module from crates/bookclerk-search-words, and the
// tiny model its tests run on, into build/ (`npm run build`). Needs the
// repository's Rust toolchain; rustup adds the Wasm target when it is missing.

import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

/** The Rust target the runtime takes. */
const TARGET = "wasm32-unknown-unknown";

/** The repository's root. */
const root = join(import.meta.dirname, "..", "..", "..");
/** Where the Worker imports the module from. */
const build = join(import.meta.dirname, "..", "build");

/**
 * Runs a command from the repository's root, showing its output.
 *
 * @param command - The program.
 * @param args - Its arguments.
 * @param env - Variables to add to the environment.
 */
function run(command: string, args: readonly string[], env: NodeJS.ProcessEnv = {}): void {
  execFileSync(command, args, { cwd: root, stdio: "inherit", env: { ...process.env, ...env } });
}

mkdirSync(build, { recursive: true });
run("rustup", ["target", "add", TARGET]);
run(
  "cargo",
  ["build", "--release", "--locked", "--lib", "-p", "bookclerk-search-words", "--target", TARGET],
  // The graph's matrix products run several times faster with vector
  // instructions, which every current engine has.
  {
    CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS: "-Ctarget-feature=+simd128",
    RUSTFLAGS: undefined,
  },
);
copyFileSync(
  join(root, "target", TARGET, "release", "bookclerk_search_words.wasm"),
  join(build, "search_words.wasm"),
);
run("cargo", [
  "run",
  "--locked",
  "-p",
  "bookclerk-search-words",
  "--example",
  "tiny_model",
  "--",
  build,
]);
