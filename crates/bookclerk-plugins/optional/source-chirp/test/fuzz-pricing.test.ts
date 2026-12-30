/**
 * Fuzzing for the reader of Chirp's product pricing, as the fuzzing ADR asks
 * of boundaries outside the Rust workspace
 * (docs/adr/untrusted-input-fuzzing.md, decision 6).
 *
 * Target `chirp_pricing`: the input is one `currentProduct` object (JSON
 * text). Its price reaches cards, the library's price history and the
 * comparison between stores. Each seed under `fuzz/` is replayed, then
 * seeded mutations of them are checked against an independent oracle:
 *
 * - a price is 0 to 10,000,000 cents in USD, labelled `FREE` exactly at 0,
 *   and is one of the amounts the answer states;
 * - a regular price is `discountedPriceCents`, above the price, with its
 *   dollar label;
 * - a sale end comes only with a regular price, and is the last second of
 *   the UTC day `timeLeftInDays` days ahead;
 * - a refusal is an `unavailable` plugin error, and reading the same answer
 *   twice gives the same result.
 *
 * `FUZZ_SEED` and `FUZZ_ITERATIONS` pick another run; a failure prints the
 * seed, iteration and input that reproduce it.
 */

import { PluginError } from "./sdk.ts";

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

import type { PurchaseHint } from "@bookclerk/plugin-sdk/workerd";

const { readPricing } = await import("../src/client.ts");
const { applyPricing } = await import("../src/records.ts");

/** PRNG seed for this run. */
const SEED = Number(process.env["FUZZ_SEED"] ?? 0xc41b);
/** Mutated inputs checked per run. */
const ITERATIONS = Number(process.env["FUZZ_ITERATIONS"] ?? 4000);
/** The time the reader is given: 2026-12-27, noon UTC. */
const NOW = Date.UTC(2026, 11, 27, 12);

/** Every seed's text, by name. */
const SEEDS: ReadonlyMap<string, string> = new Map(
  readdirSync(new URL("../fuzz/chirp_pricing/", import.meta.url))
    .sort()
    .map((name) => [
      name,
      readFileSync(new URL(`../fuzz/chirp_pricing/${name}`, import.meta.url), "utf8"),
    ]),
);

/**
 * A small deterministic PRNG (mulberry32).
 *
 * @param seed - The seed.
 * @returns A function giving floats in `[0, 1)`.
 */
function prng(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/**
 * The hint an answer makes, or the refusal the reader threw.
 *
 * @param value - The parsed answer.
 * @returns The hint, or `undefined` when it was refused.
 */
function read(value: unknown): PurchaseHint | undefined {
  const hint: PurchaseHint = { productId: "1" };
  try {
    applyPricing(hint, readPricing(structuredClone(value)), NOW);
    return hint;
  } catch (err) {
    assert.ok(
      err instanceof PluginError,
      `unexpected error: ${err instanceof Error ? err.stack : String(err)}`,
    );
    assert.equal(err.code, "unavailable");
    return undefined;
  }
}

/**
 * Checks every invariant on one input.
 *
 * @param text - The input; anything but JSON text is skipped (the network
 *   path parses JSON first).
 */
function check(text: string): void {
  let value: unknown;
  try {
    value = JSON.parse(text) as unknown;
  } catch {
    return;
  }
  const hint = read(value);
  assert.deepEqual(read(value), hint, "a second read differs");
  if (hint === undefined) return;
  assert.ok(typeof value === "object" && value !== null, "a price from no object");
  const raw = value as Record<string, unknown>;
  if (hint.priceCents === undefined) {
    assert.deepEqual(hint, { productId: "1" }, "terms without a price");
    return;
  }
  const cents = Number(hint.priceCents);
  assert.ok(Number.isInteger(cents) && cents >= 0 && cents <= 10_000_000, `price ${cents}`);
  assert.equal(hint.currency, "USD");
  assert.equal(hint.priceLabel === "FREE", cents === 0, `${cents} reads ${hint.priceLabel}`);
  const label = typeof raw["discountPrice"] === "string" ? raw["discountPrice"] : "";
  // The first number of the label, as a reader of it would say it.
  const digits = /[0-9][0-9,]*(?:\.[0-9]*)?|\.[0-9]+/.exec(label)?.[0].replaceAll(",", "") ?? "";
  const stated = [raw["salePriceCents"], raw["discountedPriceCents"]].map(Number);
  assert.ok(
    cents === 0 || stated.includes(cents) || Math.abs(Number(digits) * 100 - cents) <= 0.5 + 1e-6,
    `${cents} is not stated by the answer`,
  );
  if (hint.regularPriceCents === undefined) {
    assert.equal(hint.regularPriceLabel, undefined);
    assert.equal(hint.saleEndsAt, undefined, "a sale's end without a sale");
    return;
  }
  const usual = Number(hint.regularPriceCents);
  assert.equal(usual, raw["discountedPriceCents"], "the regular price is another");
  assert.ok(usual > cents && usual <= 10_000_000, `on sale from ${usual} to ${cents}`);
  assert.equal(hint.regularPriceLabel, `$${(usual / 100).toFixed(2)}`);
  if (hint.saleEndsAt !== undefined) {
    const days = Number(raw["timeLeftInDays"]);
    const midnight = Date.UTC(2026, 11, 27 + days + 1);
    assert.equal(Date.parse(hint.saleEndsAt), midnight - 1000, "the deal's end");
    assert.ok(days >= 0, "a deal that is over");
  }
}

/** Replacement values the mutator draws from. */
const VALUES: unknown[] = [
  null,
  true,
  false,
  0,
  -1,
  1,
  1.5,
  199,
  1399,
  10_000_001,
  1e300,
  "",
  "FREE",
  "free!",
  "$0.00",
  "$4.99",
  " $4.99 ",
  "$-4.99",
  "$1,299.00",
  "$999999999999.99",
  "€4.99",
  [],
  {},
];

/**
 * One mutation of a seed: a field replaced or dropped, or a byte changed.
 *
 * @param seed - The seed's text.
 * @param random - The PRNG.
 * @returns The mutated text.
 */
function mutate(seed: string, random: () => number): string {
  const pick = <T>(items: readonly T[]): T => items[Math.floor(random() * items.length)] as T;
  if (random() < 0.8) {
    try {
      const value = JSON.parse(seed) as Record<string, unknown>;
      const key = pick(Object.keys(value));
      if (random() < 0.15) delete value[key];
      else value[key] = pick(VALUES);
      return JSON.stringify(value);
    } catch {
      // A seed an earlier mutation broke changes by the byte.
    }
  }
  const at = Math.floor(random() * seed.length);
  return seed.slice(0, at) + String.fromCharCode(Math.floor(random() * 128)) + seed.slice(at + 1);
}

test("chirp_pricing seeds and their mutations hold the oracle", () => {
  const corpus = [...SEEDS];
  assert.ok(corpus.length >= 8, "the seed corpus is present");
  for (const [name, text] of corpus) {
    try {
      check(text);
    } catch (err) {
      assert.fail(`seed ${name}: ${err instanceof Error ? err.message : String(err)}`);
    }
  }
  const random = prng(SEED);
  for (let i = 0; i < ITERATIONS; i++) {
    const [name, seed] = corpus[Math.floor(random() * corpus.length)] as [string, string];
    let input = mutate(seed, random);
    while (random() < 0.4) input = mutate(input, random);
    try {
      check(input);
    } catch (err) {
      assert.fail(
        `FUZZ_SEED=${SEED} iteration ${i} (from ${name}) input ${JSON.stringify(input)}: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }
});

test("named chirp_pricing seeds keep their meaning", () => {
  const hint = (name: string): PurchaseHint | undefined =>
    read(JSON.parse(SEEDS.get(name) ?? "null") as unknown);
  const deal = hint("deal");
  assert.equal(deal?.priceCents, 199n);
  assert.equal(deal?.regularPriceCents, 1399n);
  assert.equal(deal?.saleEndsAt, "2026-12-30T23:59:59Z");
  assert.equal(hint("usual_price")?.regularPriceCents, undefined);
  assert.equal(hint("free_listing")?.priceLabel, "FREE");
  assert.equal(hint("no_label")?.priceLabel, "$1.99");
  assert.equal(hint("only_usual")?.priceCents, 1399n);
  assert.equal(hint("no_price")?.priceCents, undefined);
  assert.equal(hint("hostile_amounts")?.priceCents, undefined);
  assert.equal(hint("far_deadline")?.saleEndsAt, undefined);
});
