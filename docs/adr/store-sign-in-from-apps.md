# ADR: Store sign-in from an app goes through the system browser

- **Status:** Accepted. Amended 2026-12-27: the library writes the form
  that asks for a store's password (decision 8). Who may open a sign-in's
  pages, and what the page of point 7 says about the person, are decided in
  [Sign-ins finish where they started](sign-ins-finish-where-they-started.md)
- **Date:** 2026-12-22

## Context

A store such as Audible is connected by signing in on the store's own page.
The library's plugin serves that page under a one-use path on the library's
origin (`/api/portal/sign-in/<token>`), and the web app opens it in a new
tab beside **Accounts**.

A clerk has no such tab. It is a client of a library: it runs no plugin and
opens no port, so it cannot serve the sign-in, and until now a person had to
open the library in a browser to connect a store. The desktop window has no
tabs either, and shows only the app's own pages.

We considered three ways for an app to sign in to a store:

- **A second window in the app.** The person would type a store password
  into a window with no address bar, without their saved passwords, passkeys
  or browser extensions, and Amazon treats embedded browsers with suspicion.
- **The system browser, returning to a temporary port.** It works for tools
  that finish the sign-in themselves. Here the library finishes it, so
  nothing needs to come back, and a clerk would have to open a port.
- **The system browser, returning through a registered link.** The browser
  shows the last page, and a link there brings the app forward.

## Decision

1. **The system browser shows every store sign-in an app starts.** The
   desktop app asks the system to open the address; it never shows a store's
   page in its own window.
2. **The library signs in.** A clerk asks its library with its library card
   (`/api/clerk/v1/stores`). The library's plugin runs the sign-in and the
   library seals the account, as if the person had started it on the
   library's **Accounts** page, under the same rules. The clerk never holds
   a store's credentials. A password for a store that takes one passes
   through the clerk once and is not kept.
3. **The address handed over works once.** An operating system may start the
   browser with the address on a command line, which other accounts on the
   computer can read. So the library answers a separate path that its first
   visit spends, within two minutes. That visit is redirected to the page of
   point 7 under a fresh path, which keeps working while the sign-in may
   still finish, so the browser can go back to it. The clerk joins the path
   to the origin its card is for, and takes no other address from the
   library.
4. **`bookclerk://` only brings the app forward.** The packages register the
   scheme. The sign-in's last page, which the library serves itself, links to
   `bookclerk://open` when an app started it. Any page can open such a link,
   so it carries nothing and the app never reads its text. The clerk learns
   the result by asking the library again.
5. **A plugin says when its sign-in is finished.** `SignInResponse.finished`
   (ordinal 3) marks the answer that ends the browser's part. The library
   then shows its own last page instead of the plugin's, because only the
   library knows where the person came from.
6. **A desktop app that is a branch uses its own localhost address.** It
   [runs its server](install-setup.md), so its window opens the sign-in at
   `http://localhost:<port>`, on a path that works once as in point 3, and
   comes back as in point 4. While the app serves no localhost address
   (another program holds the port, or `daemon.listen` leaves localhost
   out), the window says so and starts nothing.

7. **The library introduces every sign-in** (2026-12-25). A plugin's pages
   stand on the library's own address, where a person might take them for
   the library's and type their Bookclerk password. So the first page of
   each sign-in, in the web app too, is the library's: it names the plugin,
   says where the sign-in goes on and what never to enter there, and has
   the one button that leads there. A frame around the plugin's pages was
   the alternative, but stores refuse to run inside one. The pages keep
   their sandbox and may still load from and post to any `https` address,
   because a store's own sign-in does.
8. **The library writes the form that asks for a store's password**
   (2026-12-27). Password managers don't fill a sandboxed page, because its
   origin is opaque, so Amazon's proxied page could not be filled. A plugin
   may now describe a form (`SignInResponse.form`: labelled user name,
   password, choice and hidden fields, in plain text), and the library
   writes the page on its own origin with no script. We considered letting
   a plugin mark its own page as free of scripts and serving that outside
   the sandbox. We decided against it: browsers fill a saved Bookclerk
   login into any password field on the library's address, so a plugin's
   page could hold a field the person never sees and collect it with one
   click. On the library's page every field but plain values is shown and
   labelled. That alone doesn't stop a click on a form the browser already
   filled, so the library compares each password with its own before the
   plugin gets it: the operator token, the password of the person signing
   in, and that of the user the form names. A match is refused and never
   leaves the library. The second button sends no user name or password at
   all, and a plugin's redirect can't make the browser send the form
   again. The store's own pages stay in the sandbox and follow when the
   store asks for more than a password.

## Consequences

- Every sign-in to a store takes one more click.
- A store password typed into the library's form passes through the library
  and the plugin on its way to the store, as it already did on the proxied
  page. Neither logs or keeps it, and the library redacts it from logs while
  the request runs and for a minute after.
- The library's form stands on the library's address, so a password manager
  offers the Bookclerk login there first. The form says not to use it, and
  the person picks the store's login by searching for it.
- Someone who uses one password for Bookclerk and the store has to sign in
  on the store's own page.
- A login that another system checks (an integration's user name and
  password) can't be compared, so for those only the form's warning
  stands.
- Passwords sent to stores are counted for each person, so the comparison
  can't be used to guess one. Too many in a row have to wait, as at the
  library's own sign-in.
- A clerk connects a store without opening a port and without its person
  finding the library's address.
- The person keeps their browser's address bar, saved passwords and
  passkeys on the store's page.
- An older library has no `/api/clerk/v1/stores`. The clerk says that the
  library may need an update, and still links to the library's own
  **Accounts** page.
- Where the scheme isn't registered (a build run from the source tree, or
  an AppImage that was not integrated), the link does nothing and the person
  switches back by hand. The account shows up in the app either way.
- Anyone who reads the browser's command line before the browser loads the
  page could spend the address first. They would then be signing in to a
  store on the person's behalf, and the person's own visit would fail; no
  library session or store credential is exposed.
