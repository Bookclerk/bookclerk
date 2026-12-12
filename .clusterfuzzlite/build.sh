#!/bin/bash -eu
# Builds every cargo-fuzz target and packages its checked-in seed corpus.
# Invoked by ClusterFuzzLite inside the image from .clusterfuzzlite/Dockerfile;
# $SRC, $OUT and the sanitizer flags come from the base image.

cd "$SRC/bookclerk/fuzz"
# The repo's .cargo/config.toml points target-dir at the workspace root, so pin
# it here to know where the binaries land.
export CARGO_TARGET_DIR="$PWD/target"
# Keep overflow checks and debug assertions on: -O alone turns them off, and
# integer overflow in the parsers is a bug class the targets must report.
cargo fuzz build -O --debug-assertions

release_dir="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release"
targets=$(cargo fuzz list)

# The sanitized binaries carry debug info for every dependency, so together
# they take most of the runner's disk, and $OUT is on that same disk. Copying
# them while the build tree still held them ran out of space once there were
# about 130 targets, so drop the intermediate artifacts first and move each
# binary out instead of copying it: the build tree's copy (a hard link in
# deps/ and one in release/) is gone before the next one is written
# (docs/contributing/fuzzing.md#build-disk-use).
df -h "$OUT"
rm -rf "$release_dir/build" "$release_dir/incremental" "$release_dir/.fingerprint"
find "$release_dir/deps" -maxdepth 1 -type f \( -name '*.rlib' -o -name '*.rmeta' -o -name '*.so' -o -name '*.d' \) -delete
df -h "$OUT"

for target in $targets; do
  cp "$release_dir/$target" "$OUT/"
  # Only the hard links of this target's binary: deps/<target>-<16 hex>.
  rm -f "$release_dir/$target"
  find "$release_dir/deps" -maxdepth 1 -type f -regextype posix-extended \
    -regex ".*/deps/$target-[0-9a-f]{16}" -delete
  if [ -d "corpus/$target" ]; then
    (cd "corpus/$target" && zip -q -r "$OUT/${target}_seed_corpus.zip" .)
  fi
  # libFuzzer picks up `<target>.dict` (token dictionary) and
  # `<target>.options` (libFuzzer INI with a `[libfuzzer]` section whose `max_len`
  # matches the target's early-return cap)
  # from beside the binary.
  for ext in dict options; do
    if [ -f "dictionaries/$target.$ext" ]; then
      cp "dictionaries/$target.$ext" "$OUT/$target.$ext"
    fi
  done
done
df -h "$OUT"
