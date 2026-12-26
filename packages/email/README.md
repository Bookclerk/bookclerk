# @bookclerk/email

A build-time library for Bookclerk's email notifier plugins. It is not
published and not a plugin: a guest that sends email links it as a
`file:` dependency and bundles it into its `modules/` with esbuild, so
nothing from it loads at run time but what the bundle carries.

| Module | What it holds |
| --- | --- |
| `@bookclerk/email/mime` | The MIME writer: quoted-printable bodies, RFC 2047 header words, mailboxes, RFC 5322 dates, stable `Message-ID`s, and `buildMessage`, which nests the text, the HTML and inline images |
| `@bookclerk/email/components` | `BrandedMessage`, the index-card layout every Bookclerk email uses, built from React Email's components (`react-email`) |
| `@bookclerk/email/render` | `renderBranded`, which renders that layout with React Email's renderer, without Prettier |
| `@bookclerk/email/theme` | The colors, fonts, corners and logo of the library's theme, the classic ones, and the content width |
| `@bookclerk/email/mark` | The Bookclerk mark as PNG bytes, sent as an inline image (`cid:mark@bookclerk`) so nothing is fetched when a message is opened |
| `@bookclerk/email/ids` | The mark's `Content-ID` |

A guest that bundles it:

- installs React, React DOM, `react-email` (the components) and
  `@react-email/render` itself (they are peer dependencies here), so the
  bundle holds one copy of each;
- bundles with the `workerd` export condition, which picks React Email's
  and React DOM's edge builds, and aliases `react-dom/server` to
  `react-dom/server.edge`;
- leaves `prettier` out of the bundle: the renderer imports it only for
  pretty output, which `renderBranded` never asks for.

The email notifier (`crates/bookclerk-plugins/optional/notifier-email`)
is the first user; its `scripts/bundle-options.ts` has the esbuild
options, and its tests cover this library (the render test bundles the
layout the same way and runs it).

Licensed MIT OR Apache-2.0, like the plugin SDKs, since plugins link it.
