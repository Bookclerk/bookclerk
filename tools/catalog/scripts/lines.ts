// Lines of the JSON Lines files the scripts hand each other.
//
// Node's readline also ends a line at U+2028 and U+2029. JSON text may hold
// both unescaped, and some of the catalog's descriptions do, so a line of
// such a file ends at a line feed and at nothing else.

import type { Readable } from "node:stream";

/**
 * A stream's lines.
 *
 * @param input - UTF-8 text.
 * @yields Each line without its line feed; empty ones are left out.
 * @throws Error when the stream fails.
 */
export async function* linesOf(input: Readable): AsyncGenerator<string> {
  input.setEncoding("utf8");
  let rest = "";
  for await (const chunk of input as AsyncIterable<string>) {
    const lines = chunk.split("\n");
    lines[0] = rest + (lines[0] ?? "");
    rest = lines.pop() ?? "";
    for (const line of lines) if (line.trim() !== "") yield line;
  }
  if (rest.trim() !== "") yield rest;
}
