#!/bin/bash -eu
# Builds every cargo-fuzz target and packages its checked-in seed corpus.
# Invoked by ClusterFuzzLite inside the image from .clusterfuzzlite/Dockerfile;
# $SRC, $OUT and the sanitizer flags come from the base image.

cd "$SRC/bookclerk/fuzz"
# The repo's .cargo/config.toml points target-dir at the workspace root, so pin
# it here to know where the binaries land.
export CARGO_TARGET_DIR="$PWD/target"
# One sanitized crate can take 5 GiB to compile, and with a job per CPU enough of
# them overlap to run a 4-CPU, 15 GiB runner out of memory and lose it
# (docs/contributing/fuzzing.md#build-memory-use). So allow one job per 5 GiB,
# and never more than one per CPU.
mem_kib=$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)
jobs=$((mem_kib / (5 * 1024 * 1024)))
cpus=$(nproc)
[ "$jobs" -le "$cpus" ] || jobs=$cpus
[ "$jobs" -ge 1 ] || jobs=1
export CARGO_BUILD_JOBS=$jobs
echo "building with $jobs parallel jobs ($cpus CPUs, $((mem_kib / 1024)) MiB of memory)"
# Keep overflow checks and debug assertions on: -O alone turns them off, and
# integer overflow in the parsers is a bug class the targets must report.
cargo fuzz build -O --debug-assertions

release_dir="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release"
targets=$(cargo fuzz list)

# The sanitized binaries carry debug info for every dependency, so together
# they take most of the runner's disk, and $OUT is on that same disk. Copying
# them while the build tree still held them ran out of space once there were
# about 130 targets. So set the binaries aside (a rename on the same disk),
# delete the rest of the build tree, and move each binary into $OUT, so no
# binary is on disk twice for longer than its own copy
# (docs/contributing/fuzzing.md#build-disk-use).
bins="$PWD/target-bins"
rm -rf "$bins"
mkdir "$bins"
for target in $targets; do
  mv "$release_dir/$target" "$bins/"
done
df -h "$OUT"
rm -rf "$CARGO_TARGET_DIR"
df -h "$OUT"

for target in $targets; do
  mv "$bins/$target" "$OUT/"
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
rmdir "$bins"
df -h "$OUT"
