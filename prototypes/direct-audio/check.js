// Drives the page in Chromium. Usage: node check.js <address>
const { chromium } = require("playwright");
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
(async () => {
  const browser = await chromium.launch({ args: ["--autoplay-policy=no-user-gesture-required"] });
  let bad = 0;
  await Promise.all(
    ["ahead", "live", "plain"]
      .flatMap((mode) => [false, true].map((long) => [mode, long]))
      .filter(([m, l]) => m !== "plain" || !l)
      .map(async ([mode, long]) => {
        const page = await (await browser.newContext()).newPage();
        const name = `${mode}${long ? " (long)" : ""}`;
        const at = () => page.evaluate(() => document.getElementById("audio").currentTime);
        try {
          await page.goto(process.argv[2]);
          await page.waitForFunction(
            () => document.getElementById("state").textContent.startsWith("Connected"),
            null,
            { timeout: 25000 },
          );
          await page.selectOption("#mode", mode);
          if (long) await page.check("#long");
          await page.click("#start");
          await wait(4000);
          const played = await at();
          await page.click("#jump");
          await wait(3000);
          const jumped = await at();
          if (mode === "ahead")
            await page.waitForFunction(
              () => /about (6|7)\d minutes/.test(document.getElementById("saved").textContent),
              null,
              { timeout: 40000 },
            );
          // The page stops answering for 15 s while the book plays at 8x, past
          // whatever the browser had already buffered.
          const from = await page.evaluate(() => {
            const a = document.getElementById("audio");
            window.asleep = true;
            a.playbackRate = 8;
            a.currentTime += 900;
            return a.currentTime;
          });
          await wait(15000);
          const asleep = Math.round((await at()) - from);
          // Then the browser freezes the page itself, as it may in the background.
          const cdp = await page.context().newCDPSession(page);
          await page.evaluate(() => (window.asleep = false));
          await wait(2000);
          const before = await at();
          await cdp.send("Page.setWebLifecycleState", { state: "frozen" });
          await wait(8000);
          await cdp.send("Page.setWebLifecycleState", { state: "active" });
          const frozen = Math.round((await at()) - before);
          const survives = mode === "live" ? asleep < 60 : asleep > 100;
          const ok = played > 2 && jumped > 601 && survives;
          bad += !ok;
          console.log(ok ? "ok  " : "FAIL", name, { played, jumped, asleep, frozen });
        } catch (e) {
          bad++;
          console.log(
            "FAIL",
            name,
            e.message.split("\n")[0],
            await page.textContent("#log").then((t) => t.slice(0, 600)),
          );
        }
      }),
  );
  await browser.close();
  process.exit(bad ? 1 : 0);
})();
