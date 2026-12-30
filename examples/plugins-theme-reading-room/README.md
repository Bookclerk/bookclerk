# Reading Room

An example theme: green baize, oak and brass, square corners, a serif for
everything and the library's own logo. It sets every color, so it shows what
each one is for.

A theme has no code. The package is `plugin.toml`, `theme.json` and the two
logos:

```bash
cargo plugin -- check examples/plugins-theme-reading-room
cargo stage-plugins --examples --skip-build
```

Then choose it under **Settings**, **Look**, or with
`bookclerk theme use theme_reading_room`. How to write one is in
[Themes](../../docs/plugins/themes.md).

The lettering of the logo is set in Literata, under the SIL Open Font License
like the copy the web app bundles.

Sibling: [`plugins-theme-harbor`](../plugins-theme-harbor/), which has no logo.
