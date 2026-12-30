# The library's look

This page explains how an administrator changes how a library looks: its
colors, fonts, corners and logo, in the web app and in the email it sends.

Every patron sees the same look. Each still chooses light or dark for
themselves.

## Choose a look

1. Install a theme, like any plugin:

   ```sh
   bookclerk plugins install cargo:bookclerk-plugin-theme-forest@1.0.0
   ```

   A theme only holds colors, font names and a logo. It runs nothing and
   asks for no permission.
2. Open **Settings**, **Look**. Each theme shows a small picture of its light
   and dark appearance.
3. Choose **Use this look**. Pages that are open change within a few seconds,
   and the next email uses it.

Owners and Administrators see the page, and so does the operator.

From the command line:

```sh
bookclerk theme list            # the installed themes; one is marked as in use
bookclerk theme use theme_forest
bookclerk theme reset           # back to the classic look
```

`theme use` takes the id or the plugin key.

## What happens when you choose

Bookclerk checks the theme and stores its own copy in the library database.
The web app and email use only that copy. So:

- **Updating a theme changes nothing by itself.** After
  `bookclerk plugins update`, the Look page offers the new version. Apply it
  there, or run `theme use` again.
- **Every branch that shares the library shows the same look**, whether or
  not it has the package.
- **Uninstalling the theme** goes back to the classic look.
- **A theme that can't be read** is replaced by the classic look until you
  choose again. The Look page says so, and the log has the reason.

A copy that is no longer used is kept for at least 30 days, then removed the
next time somebody chooses a look.

## When a theme is refused

The Look page lists a theme it can't use with the reason, such as colors that
are too close to read. Tell its author; [Themes](../plugins/themes.md) has the
rules. Nothing changes until you choose a theme that passes.

## API

| Method | Path | Who | Result |
| --- | --- | --- | --- |
| `GET` | `/api/theme` | Everyone, signed in or not | The look's name, `revision`, values and logo addresses |
| `GET` | `/api/theme.css` | Everyone | The web app's style sheet for it, with its revision; only the revision for the classic look |
| `GET` | `/api/theme/logos/{revision}/{slot}` | Everyone | A logo; `slot` is `light` or `dark` |
| `GET` | `/api/config/themes` | Administrators, Owners, the operator | The installed themes and the choice |
| `PUT` | `/api/config/themes` | The same | Choose: `{"theme": {"key", "version"}}`, or `{"theme": null}` for the classic look |

The first three are open because the sign-in page has the look too. They say
nothing about the library but its look.

## Next steps

- [Themes](../plugins/themes.md): write your own.
- [Managing plugins](plugins.md): installing, updating and removing.
- [Notifications](notifications.md#the-email-notifier): what an email holds.
