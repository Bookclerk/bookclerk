# Bookclerk: your personal book clerk

{{#prerelease}}> **Pre-release.** Bookclerk has no stable release yet. The development version is unstable: settings and the library format may change between updates.

{{/prerelease}}Bookclerk gives every reader the freedom to discover, buy, organize and enjoy books across formats, stores and devices. It starts with audiobooks.

Independent, free and open source. Yours to run on Linux, macOS or Windows. Works with Libro.fm, Chirp, GraphicAudio and LibriVox, and more through plugins.

{{#demo}}- [Try the live demo]({{demoUrl}}): your own copy of Bookclerk in the browser for 30 minutes
{{/demo}}{{#prerelease}}- [Try the preview]({{origin}}/download)
{{/prerelease}}{{#released}}- [Download {{releaseTag}}]({{origin}}/download)
{{/released}}- [Documentation]({{origin}}/docs) ([as Markdown]({{origin}}/docs/README.md), [llms.txt]({{origin}}/llms.txt))
- [Source code on GitHub]({{repo}})

## Find it, buy it anywhere, enjoy it your way

1. **Find your next book.** Browse suggestions picked for you, or search every store at once. Play a sample, compare prices, and keep one wishlist for all of them.
2. **Buy it where you like.** The choice of bookstore is yours. Connect your store accounts once, and the books you own there appear together in one library.
3. **Listen your way.** Play it in your browser or a phone app, or save it to the folder your own player reads. Bookclerk names, tags and files each book for you.
{{#demo}}
Have a look around first: the [live demo]({{demoUrl}}) gives you a private copy of Bookclerk for 30 minutes, with a sample library to explore. Browse suggestions, search the stores, or connect a store and see your own books arrive. Downloads are switched off, and your stores are signed out when the demo ends.
{{/demo}}
## Suggestions you have a say in

One reader wants every new romantasy. Another never wants to see one again. A good book clerk looks after both, so Bookclerk shows you what it thinks you like and lets you correct it.

- **See the reason.** Every row says why it is there: a series to finish, an author you follow, or a book you wished for.
- **Turn it up or down.** My taste shows the interests behind your suggestions. Ask for more or less of each one, and leave out the books that don't speak for you.
- **Say never (planned).** Rule out a genre or a kind of content for good. This is not built yet; today you can turn an interest down, but not off.

Nobody can pay for a place in your suggestions. That is one of [the principles we hold ourselves to]({{origin}}/principles).

## A library that works for you

- **One wishlist for every store.** Wish for a book once, whoever sells it. Follow a series, an author or a narrator and hear when something new turns up.
- **Every purchase, properly placed.** Each book gets its cover, chapters and clean details, and is filed in a folder, on a NAS or in cloud storage.
- **Plays where you listen.** Listen in the browser, in phone apps made for Audiobookshelf, or through your own Audiobookshelf server.
- **Runs on your hardware.** A laptop, a home server or a NAS. Use it from the browser, or script it from the command line.
- **Shared with your people.** Family and friends you invite get their own sign-in, wishlist and suggestions. You decide who can do what.
- **Private by design.** No Bookclerk account to create. Add-ons run sealed off from your files and reach only the sites you approve.

## The library, in your browser

Bookclerk's web interface lists every book in one library with its store and status (acquired, queued, downloading, not acquired). Screenshots of each release will appear here.

## Starting with audiobooks. Built for books.

Bookclerk is for audiobooks today. These are plans, not features: none of them is ready yet, and we would rather say so than set a date.

- **eBooks and comics (planned).** One home for everything you read, with the audiobook, the eBook and the graphic novel of a story side by side.
- **Podcasts (planned).** Follow the shows you like and keep their episodes beside your books.
- **Sale alerts (planned).** Hear when a book on your wishlist drops in price, at whichever store it happens.

[Follow development on GitHub]({{repo}})

## Build the part you wish existed

A bookstore we don't cover, a better source of book details, an alert in the chat you use: each is a plugin. Write it in TypeScript, Python or Rust with the same tools our own stores are built with, and license it as you like.

Bookclerk runs each plugin in its own sandbox with only the access it declares, so readers can try yours without handing over their computer.

[Build with Bookclerk]({{origin}}/developers) or [read the plugin docs]({{origin}}/docs/plugins).

```sh
# build and run the development version
git clone {{repo}}
cd bookclerk
cargo dev

# check a plugin before you publish it
cargo plugin -- check ./my-plugin
```

## Before you start

### Can I use Bookclerk today?

{{#prerelease}}You can try the development version, but there is no stable release yet. Settings and the library format may change between updates, and an update can mean starting your library over.{{/prerelease}}{{#released}}Yes. {{releaseTag}} is the current release. Download it from the [download page]({{origin}}/download).{{/released}}

{{#demo}}### Can I try Bookclerk without installing it?

Yes. The [live demo]({{demoUrl}}) gives you your own copy of Bookclerk in the browser for 30 minutes. It comes with a sample library, and you can browse suggestions, search the stores and sign in to your own. It cannot download books, and it signs your stores out and deletes everything when the demo ends.

{{/demo}}### Which stores are supported?

Libro.fm, Chirp and GraphicAudio, and LibriVox for free public domain books. You can turn each one on or off, and plugins can add more.

### Is it only for audiobooks?

Mostly, for now. Podcast episodes you have at a store can already appear in your library. Following podcasts, eBooks and comics are planned, and not ready yet.

### Do I need a server?

No. Bookclerk runs on an ordinary computer and you use it from your browser. A home server or NAS lets it keep working while your computer is off.

### Is my store password safe?

Your store sign-ins are encrypted and stored in your own library on your own machine. Bookclerk sends them only to the store they belong to, and you can protect the encryption key with a password of your own.

### What can I do with the files?

Keep them as personal copies of books you bought and listen on your own devices. Please do not share them, and check the store's terms and the laws where you live.

### What does Bookclerk cost?

Nothing. Bookclerk is free software under the AGPL. You still buy your books from the stores.
