// The few pages a person sees on the relay: the confirm screen before
// Hardcover, the "linked" page of a pickup sign-in, and the error page.
// Plain HTML with no script and no style sheet, under a CSP that allows
// neither.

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
 * Wraps a page body.
 *
 * @param title - Page title (already safe text).
 * @param body - Body HTML.
 * @returns The document.
 */
function page(title: string, body: string): string {
  return `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>${title}</title>
</head>
<body>
${body}
</body>
</html>
`;
}

/**
 * The confirm screen: names the library the sign-in will link, so a link
 * someone else sent does not complete unnoticed.
 *
 * @param target - What the sign-in links: the library's host, or undefined
 *   for a pickup sign-in (the library fetches the code itself).
 * @param action - The path the Continue form posts to.
 * @returns The page.
 */
export function confirmPage(target: string | undefined, action: string): string {
  const where =
    target === undefined
      ? "the Bookclerk library or app that sent you here"
      : `the Bookclerk library at <strong>${escapeHtml(target)}</strong>`;
  return page(
    "Link Hardcover to Bookclerk",
    `<h1>Link Hardcover to Bookclerk</h1>
<p>You are about to link your Hardcover account to ${where}.</p>
<p>Continue only if you started this from your own library just now.</p>
<form method="post" action="${escapeHtml(action)}">
<button type="submit">Continue to Hardcover</button>
</form>`,
  );
}

/**
 * The page a pickup sign-in ends on.
 *
 * @returns The page.
 */
export function linkedPage(): string {
  return page(
    "Hardcover linked",
    `<h1>Hardcover linked</h1>
<p>Your library is finishing the link. You can close this tab.</p>`,
  );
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
