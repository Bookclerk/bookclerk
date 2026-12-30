#!/bin/bash -eu
# Builds the cargo-fuzz targets and packages each one's checked-in seed corpus:
# every target, the ones of shard i/n when CFL_EXTRA_FUZZ_SHARD=i/n is set, or
# the ones CFL_EXTRA_FUZZ_TARGETS names (ClusterFuzzLite passes only
# CFL_EXTRA_* variables into this container).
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

# This is the image's own copy of the checkout, so the manifest can be cut down
# to the shard's targets (docs/contributing/fuzzing.md#build-disk-use).
if [ -n "${CFL_EXTRA_FUZZ_SHARD:-}" ]; then
  python3 ../scripts/fuzz_shard.py --manifest Cargo.toml --shard "$CFL_EXTRA_FUZZ_SHARD"
elif [ -n "${CFL_EXTRA_FUZZ_TARGETS:-}" ]; then
  # Only what the pull request can change (docs/contributing/fuzzing.md#build-time).
  python3 ../scripts/fuzz_shard.py --manifest Cargo.toml --targets "$CFL_EXTRA_FUZZ_TARGETS"
fi
targets=$(cargo fuzz list)

if [ "$SANITIZER" = coverage ]; then
  # What the base image's cargo wrapper does in place of cargo-fuzz (a plain
  # `cargo build`, with the target sources mapped to absolute paths), without
  # what filled the disk: it built incrementally and with debug info, and then
  # copied the whole build tree. Coverage reads the map embedded in each
  # binary and needs neither (docs/contributing/fuzzing.md#build-disk-use).
  for dir in $(find . -name '*.rs' -not -path './target/*' | cut -d/ -f2 | sort -u); do
    RUSTFLAGS="$RUSTFLAGS --remap-path-prefix $dir=$PWD/$dir"
  done
  export RUSTFLAGS="$RUSTFLAGS -C debug-assertions=no -C debuginfo=0"
  # Only the Rust code is measured. The image's clang writes C coverage in an
  # older format than this compiler's profile runtime reads, and a target that
  # linked both crashed on exit and lost its whole profile
  # (docs/contributing/fuzzing.md#coverage-tools).
  for flag in -fprofile-instr-generate -fcoverage-mapping; do
    CFLAGS="${CFLAGS//$flag/}"
    CXXFLAGS="${CXXFLAGS//$flag/}"
  done
  export CFLAGS CXXFLAGS
  CARGO_INCREMENTAL=0 cargo build --bins
  built="$CARGO_TARGET_DIR/debug"
  # The report must be made with this toolchain's own LLVM tools: the runner
  # image's can be older, and then read none of the profiles
  # (docs/contributing/fuzzing.md#coverage-tools).
  sysroot=$(rustc --print sysroot)
  host=$(rustc -vV | sed -n 's/^host: //p')
  mkdir -p "$OUT/llvm-tools/bin" "$OUT/llvm-tools/lib"
  cp "$sysroot/lib/rustlib/$host/bin/llvm-profdata" \
    "$sysroot/lib/rustlib/$host/bin/llvm-cov" "$OUT/llvm-tools/bin/"
  cp "$sysroot"/lib/libLLVM.so.* "$OUT/llvm-tools/lib/"
else
  # Keep overflow checks and debug assertions on: -O alone turns them off, and
  # integer overflow in the parsers is a bug class the targets must report.
  # Debug info is most of each binary, so the linker compresses it: with zlib,
  # because the runner image's symbolizer cannot read zstd
  # (docs/contributing/fuzzing.md#build-disk-use).
  export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,--compress-debug-sections=zlib"
  cargo fuzz build -O --debug-assertions
  built="$CARGO_TARGET_DIR/x86_64-unknown-linux-gnu/release"
fi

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
  mv "$built/$target" "$bins/"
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
