// The few pages a person sees on the relay: the confirm screen before
// Hardcover, the page with the finish code after it, and the error page.
// Branded for Bookclerk and the sign-in target with one inline style sheet
// (allowed by its hash in the CSP) and data-URL logos; no script, and
// nothing loaded from elsewhere.

import { BOOKCLERK_MARK, HARDCOVER, type TargetBrand } from "./brands.ts";

/**
 * The pages' style sheet. The CSP allows exactly this text by its hash
 * ({@link STYLE_HASH}); a test fails when the two drift apart. Colors are
 * Bookclerk's (the site's paper, ink, teal and brick, light and dark); each
 * target's accent colors the Continue button under the target's class on
 * `<body>`, so the sheet stays one fixed text.
 */
export const STYLE = `:root{color-scheme:light dark;--paper:#fbf7ee;--card:#fffdf7;--ink:#0b3553;--soft:#1a4a6b;--fold:#e7d3ac;--teal:#2e615d;--brick:#a33b28}
@media (prefers-color-scheme:dark){:root{--paper:#121c26;--card:#1e2d3a;--ink:#f3e5c6;--soft:#d4c4a0;--fold:#243240;--teal:#7cc2bc;--brick:#f08c77}}
*{box-sizing:border-box}
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;padding:24px;background:var(--paper);color:var(--ink);font:400 17px/1.55 "Source Sans 3","Segoe UI",Candara,system-ui,sans-serif}
main{width:100%;max-width:440px;background:var(--card);border:1px solid var(--fold);border-radius:14px;padding:32px 28px;box-shadow:0 10px 30px rgba(11,53,83,.12)}
.marks{display:flex;align-items:center;justify-content:center;gap:14px;margin-bottom:20px}
.marks img{width:56px;height:56px;border-radius:12px}
.marks .to{color:var(--soft);font-size:22px}
h1{margin:0 0 12px;text-align:center;font:600 26px/1.25 Literata,Georgia,"Times New Roman",serif}
p{margin:0 0 12px;color:var(--soft)}
strong{color:var(--ink);word-break:break-all}
.warn{border-left:3px solid var(--brick);padding-left:10px}
.code{margin:20px 0;padding:14px 8px;border:1px dashed var(--teal);border-radius:10px;text-align:center;color:var(--ink);font:600 30px/1.2 ui-monospace,Consolas,Menlo,monospace;letter-spacing:.12em;user-select:all}
form{margin:20px 0 0}
button{width:100%;border:0;border-radius:10px;padding:12px 16px;font-family:inherit;font-size:17px;font-weight:600;line-height:1.2;cursor:pointer}
.hardcover button{background:#6366f1;color:#fff}
button:hover{filter:brightness(1.08)}
button:focus-visible{outline:3px solid var(--teal);outline-offset:2px}
footer{margin-top:20px;text-align:center;font-size:14px;color:var(--soft)}`;

/**
 * The CSP source that allows {@link STYLE}: its SHA-256 in base64.
 */
export const STYLE_HASH = "'sha256-nuguY9X0IoFhstF4kaEZMWuq90ReSjkRR8Bn1hP2EUI='";

/** The sign-in targets the relay serves, by the class their pages carry. */
const TARGETS: Readonly<Record<string, TargetBrand>> = { hardcover: HARDCOVER };

/**
 * Escapes text for HTML element content and double-quoted attributes.
 *
 * @param text - Untrusted text.
 * @returns Escaped text.
 */
export function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

/**
 * Wraps a page body in the branded card: Bookclerk's mark beside the
 * target's logo, the body, and a footer naming the relay.
 *
 * @param title - Page title (already safe text).
 * @param body - Body HTML.
 * @param target - The sign-in target's key in {@link TARGETS}.
 * @returns The document.
 */
function page(title: string, body: string, target = "hardcover"): string {
  const brand = TARGETS[target] ?? HARDCOVER;
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>${title}</title>
<style>${STYLE}</style>
</head>
<body class="${target}">
<main>
<div class="marks"><img src="${BOOKCLERK_MARK}" alt="Bookclerk"><span class="to" aria-hidden="true">&#8594;</span><img src="${brand.logo}" alt="${escapeHtml(brand.name)}"></div>
${body}
<footer>Bookclerk sign-in relay</footer>
</main>
</body>
</html>
`;
}

/**
 * The confirm screen: says what the sign-in links and what comes after, so
 * a link someone else sent does not complete unnoticed.
 *
 * @param action - The path the Continue form posts to.
 * @returns The page.
 */
export function confirmPage(action: string): string {
  return page(
    "Link Hardcover to Bookclerk",
    `<h1>Link Hardcover to Bookclerk</h1>
<p>You are about to link your Hardcover account to the Bookclerk library that sent you here.</p>
<p>After Hardcover you get a short code to type into that library.</p>
<p class="warn">Continue only if you started this from your own library just now.</p>
<form method="post" action="${escapeHtml(action)}">
<button type="submit">Continue to Hardcover</button>
</form>`,
  );
}

/**
 * The page a sign-in ends on in the browser: the finish code, which the
 * library needs before it gets anything.
 *
 * @param code - The finish code, as {@link groupFinishCode} spells it.
 * @returns The page.
 */
export function finishPage(code: string): string {
  return page(
    "Your code for Bookclerk",
    `<h1>One step left</h1>
<p>Go back to your library's page and type this code there:</p>
<p class="code">${escapeHtml(code)}</p>
<p class="warn">Never give this code to anyone. If someone sent you here or asks you for it, close this page: with the code they could link your Hardcover account to their own library.</p>`,
  );
}

/**
 * A finish code as people read it: two groups of letters with a hyphen.
 *
 * @param code - The letters.
 * @returns Such as `BCDF-GHJK`.
 */
export function groupFinishCode(code: string): string {
  const half = Math.ceil(code.length / 2);
  return `${code.slice(0, half)}-${code.slice(half)}`;
}

/**
 * An error page.
 *
 * @param message - What went wrong, in plain words (escaped here).
 * @returns The page.
 */
export function errorPage(message: string): string {
  return page(
    "Sign-in did not finish",
    `<h1>Sign-in did not finish</h1>
<p>${escapeHtml(message)}</p>
<p>Go back to your library and start linking Hardcover again.</p>`,
  );
}
