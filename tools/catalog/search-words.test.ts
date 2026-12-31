// The terms and the language of searches over podcasts.

import assert from "node:assert/strict";
import { describe, it } from "vitest";

import { guessLanguages, languageByte, tellingPairs, votedLanguage } from "./search-languages.ts";
import { namePairs, podcastTerms, searchTerms, wordPairs } from "./search-terms.ts";

describe("the terms of podcasts", () => {
  it("are stems, and pairs of characters where no space parts words", () => {
    assert.deepEqual(podcastTerms("The whales' songs"), searchTerms("The whales' songs"));
    assert.deepEqual(podcastTerms("日本史 podcasts"), ["日本", "本史", "podcast"]);
    assert.deepEqual(podcastTerms("猫"), ["猫"]);
    // Half width letters are the same letters, and voice marks stay.
    assert.deepEqual(podcastTerms("ｶﾞﾗｽ"), podcastTerms("ガラス"));
    assert.notDeepEqual(podcastTerms("ガラス"), podcastTerms("カラス"));
    // Korean has spaces.
    assert.equal(podcastTerms("한국 역사").length, 2);
  });

  it("have pairs of whole words, past a middle initial", () => {
    assert.deepEqual(wordPairs("Ann B. Lee"), ["+ann b", "+ann lee", "+b lee"]);
    assert.deepEqual(wordPairs("Dr. Dolittle's Whales"), ["+dr dolittles", "+dolittles whales"]);
    assert.deepEqual(wordPairs("one 日本 two three"), ["+two three"]);
    assert.deepEqual(wordPairs("alone"), []);
    assert.deepEqual(wordPairs("top 5 tips"), ["+top 5", "+5 tips"]);
  });

  it("take pairs from a text's names only", () => {
    assert.deepEqual(namePairs("we met Ann Lee and later Jean-Luc Picard at home"), [
      "+ann lee",
      "+jean luc",
      "+luc picard",
    ]);
    assert.deepEqual(namePairs("no names here, iPhone Case"), []);
  });

  it("keeps names over common pairs in a longer episode request", () => {
    assert.deepEqual(tellingPairs("the life of Jane Austen"), ["+jane austen"]);
    assert.deepEqual(tellingPairs("the first and the last"), []);
    assert.deepEqual(tellingPairs("The Daily"), ["+the daily"]);
    assert.deepEqual(tellingPairs("Ann B. Lee"), wordPairs("Ann B. Lee"));
    // Show titles still take every pair. The phrase remains in the index.
    assert.deepEqual(wordPairs("the life of Jane Austen"), [
      "+the life",
      "+life of",
      "+of jane",
      "+jane austen",
    ]);
  });

  it("are cut from any text in time that grows with its length", () => {
    const started = Date.now();
    for (const piece of ["A", "a", "日", "A ", "Aa.", "A'", "ก่", "'"])
      for (const cut of [podcastTerms, wordPairs, namePairs]) cut(piece.repeat(100_000));
    assert.ok(Date.now() - started < 20_000);
  });
});

describe("the language of a search", () => {
  it("is told by its letters or its commonest words", () => {
    for (const [text, ...codes] of [
      ["how to start a business", "en"],
      ["historia de los reyes de españa", "es"],
      ["comment dormir avec une musique", "fr"],
      ["wie man für das alter spart", "de"],
      ["histórias para dormir e não acordar", "pt"],
      ["storie della buona notte per bambini", "it"],
      ["verhalen voor het slapen gaan", "nl"],
      ["ひとりで寝る", "ja"],
      ["中国历史", "zh", "ja"],
      ["说书", "zh"],
      ["한국 역사", "ko"],
      ["ประวัติศาสตร์", "th"],
      ["היסטוריה", "he"],
      ["تاريخ", "ar"],
      ["تاریخ گفتگو", "fa", "ur"],
      ["історія", "uk"],
      ["история", "ru", "uk", "bg", "sr"],
      ["whales"],
      ["1984"],
      [""],
    ] as const)
      assert.deepEqual(guessLanguages(text), codes.map(languageByte), text);
  });

  it("is that of what its words find when most of it is in one", () => {
    const [en, fi] = [languageByte("en"), languageByte("fi")];
    assert.deepEqual(
      votedLanguage([
        { language: fi, fit: 0.9 },
        { language: en, fit: 0.1 },
      ]),
      [fi],
    );
    assert.deepEqual(
      votedLanguage([
        { language: fi, fit: 0.7 },
        { language: en, fit: 0.3 },
      ]),
      [],
    );
    assert.deepEqual(votedLanguage([{ language: 0, fit: 1 }]), []);
    assert.deepEqual(votedLanguage([]), []);
  });

  it("is one byte for each tag a feed may write", () => {
    assert.equal(languageByte("en-US"), 1);
    assert.equal(languageByte(" EN_gb "), 1);
    assert.equal(languageByte("nb"), languageByte("no"));
    assert.equal(languageByte("iw"), languageByte("he-IL"));
    for (const tag of ["", "x", "english", "xx", "-"]) assert.equal(languageByte(tag), 0, tag);
    assert.ok(languageByte("yi") > 0 && languageByte("yi") <= 255);
  });
});
