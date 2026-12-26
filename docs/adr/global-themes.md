# ADR: A library's look is a data-only theme, frozen when it is chosen

- **Status:** Accepted
- **Date:** 2026-12-26
- **Related:** [Workers RPC and workerd](plugin-workers-rpc-workerd.md),
  [Notifications](notifications.md),
  [Untrusted-input fuzzing](untrusted-input-fuzzing.md)

## Context

A library should be able to look like itself: its own colors, fonts and
logo, in the web app and in the email it sends. Later the email editor and
other apps need the same look too.

The two places it shows are very different. The web app reads Tailwind's
theme variables from a style sheet. An email has to carry every value as an
inline style, because many mail clients drop style sheets, CSS variables,
web fonts and remote images.

People will share themes, so a theme is somebody else's content on every
page, the sign-in page included. A style sheet by a stranger can hide a
warning, cover a button, or send what a page holds to another server.

Each patron already chooses between light and dark for themselves. That
choice is not part of this decision.

## Decision

1. **A theme belongs to the library.** An Owner, an Administrator or the
   operator chooses one look for everybody. Each patron keeps their own
   choice of light or dark, and every theme brings both. Email uses the
   library's look; it never carries styles from its recipient.
2. **A theme is data.** It is a versioned `theme.json` that names *roles*
   (`page`, `text`, `accent`, …), not style rules, and up to two PNG logos.
   There is no field for a selector, a rule, a URL, a script or a font file.
   Fonts are names of fonts a device may have. An unknown key is an error.
3. **The host writes both outputs from checked values.** Colors become three
   bytes, fonts a list of plain names, choices enums. The style sheet and
   the email's values are written from those, so no text of the author's
   reaches either.
4. **What a theme leaves out comes from the classic look**, which is itself a
   document in the same format. The web app's built-in variables are
   generated from it, so there is one definition.
5. **A theme must be readable.** Text needs a contrast of 4.5:1 and fills 3:1
   on every surface they sit on, in both modes and in email. A theme that
   fails is refused, not adjusted.
6. **Themes are plugins that run nothing.** `runtime = "data"` with a
   `[theme]` table makes a package with no guest, entrypoints, settings or
   network. It is packaged, signed, installed, updated and removed like any
   other plugin, and needs no consent because it asks for nothing.
7. **Choosing freezes.** The host reads the package once, fills in every
   value, and stores the result with its logos in the library database under
   the SHA-256 of its content. Everything reads the frozen copy and checks it
   again on the way out. An update applies when an administrator applies it.
8. **A bad theme never takes a page down.** When the frozen copy is missing
   or fails a check, the classic look stands in and the log says why.
   Uninstalling the package goes back to the classic look.
9. **Email gets a snapshot, not a theme.** The host puts the email values and
   the logo into each send (`NotifySendParams.theme`). A notifier never asks
   another plugin for them. A replaced theme stays readable for 30 days
   after it was last used, so a message designed with it can still be shown.

## Consequences

- One author effort covers web and email, and a new place to show the look
  reads the same frozen document.
- A theme can't restyle a single component, add an image to a page or ship a
  font. That is the price of trusting packages from anyone. New needs become
  new roles in the format.
- Some colors stay out of themes on purpose: the banners for operator access
  and acting as someone else, store and sign-in brand buttons, QR codes and
  chart series. They must look the same in every library.
- The web app asks for one more small file before its first paint. It is
  empty for the classic look and revalidated with an `ETag`.
- The format has a version. A host refuses a version it doesn't know, and
  adding an optional role with a classic default does not need a new one.
- The check exists three times, in Rust, TypeScript and Python, so authors
  can use any SDK. Shared cases hold the three to the same messages; only
  the Rust one decides what is used.

## Alternatives

- **Custom CSS, sanitized.** Every sanitizer is a list of what was thought
  of, email can't use the result, and a page's markup would become an
  interface.
- **A plugin that renders.** It would need a guest for every page and email,
  and a runtime call between plugins.
- **Reading the package at each use.** A changed or missing file would change
  the look without anybody deciding so, and a branch without the package
  would show another look than the rest of the library.
