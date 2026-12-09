// Compiles the vendored SentencePiece Lite runtime, for `build.rs`.
//
// The vendored files stay upstream's, unchanged (see
// third_party/sentencepiece-lite/README.md), so this translation unit adds
// what they leave out before including them:
//
// - `<cstdint>`: `sentencepiece_lite.h` uses `intptr_t` without including
//   it. Older libstdc++ releases pulled it in through `<memory>` or
//   `<string>`; GCC 16's libstdc++ (16.2.1 on openSUSE) does not, and the
//   build fails there.
//   Drop this include once an upstream pin includes it itself.

#include <cstdint>

#include "sentencepiece_lite.cc"
