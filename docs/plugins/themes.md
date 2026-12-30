# Themes

This page explains how to write a theme: a plugin that changes how a
library's web app and email look. A theme has no code. It is a
`plugin.toml`, a `theme.json` and, if you like, a logo.

How an administrator chooses one is in
[The library's look](../server/look.md). Why themes work this way is in
[ADR: Global themes](../adr/global-themes.md).

## Write a theme

1. Make a folder with this `plugin.toml`:

   ```toml
   api_version = 3
   id = "theme_forest"
   name = "Forest"
   description = "Deep greens on warm paper."
   version = "1.0.0"
   runtime = "data"

   [theme]
   file = "theme.json"

   [capabilities.network]
   mode = "deny"
   ```

2. Put a `theme.json` beside it. Set only what you want to change:

   ```json
   {
     "schemaVersion": 1,
     "light": { "accent": "#256b3f", "accentText": "#1d5632" },
     "corners": "subtle"
   }
   ```

3. Check it:

   ```bash
   bookclerk-plugin check .
   ```

   Every SDK has the same command: `npx bookclerk-plugin check .` in
   TypeScript and `python -m bookclerk_plugin_sdk check .` in Python.

4. Copy the folder into `$BOOKCLERK_FILES_DIR/plugins/` of a library you
   test with, and choose it under **Settings**, **Look**. Choose it again
   after each change: the library keeps its own copy.

Two complete themes are in the repository:
[`plugins-theme-reading-room`](../../examples/plugins-theme-reading-room)
sets every color and has a logo, and
[`plugins-theme-harbor`](../../examples/plugins-theme-harbor) changes less.

> [!TIP]
> The JSON Schema in
> [`crates/bookclerk-theme/schema/theme.json`](../../crates/bookclerk-theme/schema/theme.json)
> gives completion in many editors. Point `"$schema"` at it; Bookclerk
> ignores that key.

## The manifest

`runtime = "data"` says the package has nothing to run. Such a plugin has
the `[theme]` table and nothing else besides its name, description, version
and logo: no `command`, `[workerd]`, entrypoints, settings, events or
network. It asks for no permission, so there is nothing to approve.

`name` is the name people see. `file` is the path of the `theme.json` in the
package.

## theme.json

`schemaVersion` is `1` and required. Everything else is optional, and what
you leave out comes from the classic look. An unknown key is an error.

A color is written `#rrggbb`. There are no names, no transparency and no CSS
functions.

### `light` and `dark`

Each patron chooses light or dark for themselves, so a theme has both.

| Key | Used for | Tailwind variable |
| --- | --- | --- |
| `page` | The page, and text on a filled button | `--color-paper` |
| `bar` | The top bar and the menu | `--color-bar` |
| `card` | A card on the page | `--color-card` |
| `cardInset` | A tinted panel in a card, a hovered row | `--color-card-mid` |
| `control` | A field or button on a card | `--color-card-strong` |
| `panel` | A tinted section of the page | `--color-parchment` |
| `panelStrong` | A stronger tint, such as a missing cover | `--color-fold` |
| `text` | Text, icons and the fill of a primary button | `--color-ink` |
| `textSoft` | Softer text, a primary button under the pointer | `--color-ink-soft` |
| `accent` | Fills, focus rings and progress | `--color-teal` |
| `accentText` | The accent as text | `--color-teal-text` |
| `attention` | Fills for errors and warnings | `--color-brick` |
| `attentionText` | The attention color as text | `--color-brick-text` |
| `attentionOnText` | The attention color on a primary button | `--color-brick-on-ink` |
| `scrim` | What dims the page behind a dialog | `--color-scrim` |
| `scrimOpacity` | How much it dims, 30 to 85 percent | in `--color-scrim` |

### `player`

The players are dark in both modes, so they have one set of colors.

| Key | Used for | Tailwind variable |
| --- | --- | --- |
| `page` | Behind the full-page player | `--color-player` |
| `bar` | The small player | `--color-player-bar` |
| `panel` | Chapters, speed and the queue | `--color-player-panel` |
| `text` | Text and controls | `--color-player-text` |
| `textSoft` | Quieter text | `--color-player-dim` |
| `accent` | What has been heard, the active control | `--color-player-accent` |
| `mark` | Bookmarks on the timeline | `--color-player-mark` |

### `typography`

`heading` and `body` are lists of 1 to 8 font names, tried in order. The
last one must be `serif`, `sans-serif` or `monospace`. A name is up to 48
letters, digits, spaces and hyphens.

A theme can't bring a font file. **Literata** and **Source Sans 3** come with
the web app; any other font shows only where a device has it. They set
`--font-display` and `--font-sans`.

### `corners` and `spacing`

| Key | Values | Sets |
| --- | --- | --- |
| `corners` | `square`, `subtle`, `rounded` (classic), `round` | `--radius-xs` to `--radius-3xl` |
| `spacing` | `compact`, `comfortable` (classic), `roomy` | `--spacing` |

`compact` and `roomy` are 6 percent either way. Every size in the app is a
multiple of that unit, so a bigger step would break layouts and make buttons
too small to touch.

### `logos`

| Key | Meaning |
| --- | --- |
| `light` | Path of the PNG for light surfaces, and for email |
| `dark` | Path of the PNG for dark surfaces; the light one when left out |
| `alt` | What the logo says, for people who don't see it. Required |

A logo is one PNG of at most 32 KiB, 30 to 1024 pixels high and up to 6
times as wide as it is high. It can't be animated. It takes the place of
Bookclerk's logo in the top bar, on the sign-in page and in email.

### `email`

Mail clients support far less than a browser, so an email has its own
values. Most themes leave this out: the colors then follow your `light`
colors and the fonts your `typography`.

| Key | Used for |
| --- | --- |
| `page`, `card`, `panel` | Behind the message, the message, an introduction under it |
| `text`, `mutedText` | Text and links; the sender's name and the footer |
| `accent`, `line` | The rule across the top of the message, and lines between table rows |
| `buttonBackground`, `buttonText` | The button |
| `heading`, `body` | Fonts, by the same rules as `typography` |

Every value is written into the message as an inline style. An email has no
dark set: mail clients that show a dark mode change colors on their own.

## Contrast

A theme is refused when something would be hard to read. `check` names the
pair and the contrast it found.

- Text needs **4.5:1**: `text`, `accentText` and `attentionText` on every
  surface, `text` also at 70 percent opacity, which the app uses for quieter
  text, and all text in the player and in email. The player's chapter list
  fades some text, so `text` is also checked there at 85 percent opacity and
  `textSoft` at 80 percent.
- Fills need **3:1**: `accent` and `attention` on every surface,
  `attentionOnText` on `text`, and `mark` in the player.
- `page` must be lighter than `text` in `light`, and darker in `dark`.

Colors you leave out count too. When you change `page`, check that the
classic `accentText` still reads on it.

## Limits

| What | Limit |
| --- | --- |
| `theme.json` | 16 KiB |
| Each logo | 32 KiB |
| Name, and `alt` | One line of 64 characters, without marks that change the direction of text |

## Publish and update

A theme is packaged and signed like any plugin, as one archive for every
system with target `any`:

```bash
bookclerk-plugin package .
```

Name the crate `bookclerk-plugin-theme-<id>`. The rest is in
[Plugin registry](registry.md).

Give every change a new `version`. Libraries that use the theme keep their
copy of the old one until an administrator applies the update.

When a later Bookclerk adds a role, your theme gets its classic value until
you set it. A change that would break existing themes gets a new
`schemaVersion`; a library refuses a version it doesn't know.

## Next steps

- [The library's look](../server/look.md): choosing, updating and undoing.
- [plugin.toml](manifest.md): the manifest in full.
- [Plugin registry](registry.md): names, archives and signatures.
