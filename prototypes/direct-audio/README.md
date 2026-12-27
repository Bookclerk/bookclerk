# Locked phone audio test

A throwaway tool for the first question in
[Direct connections](../../docs/adr/direct-connections.md): does a book keep
playing for an hour on a locked phone when its audio arrives over WebRTC?

This branch is never merged. The tool is not part of the workspace, has no
sign-in beyond an unguessable link, and must not stay running after a test.

## The three tests

| Test                  | How the audio arrives                                                                          |
| --------------------- | ---------------------------------------------------------------------------------------------- |
| Saved ahead           | The page saves about 70 minutes on the phone over WebRTC, and a service worker plays that copy |
| Direct, nothing saved | The service worker asks the page for each piece over WebRTC                                    |
| Ordinary web audio    | Plain HTTPS, to compare                                                                        |

Nothing falls back silently: when a path fails, playback stops and the
results say so.

## Run it

You need Rust, ffmpeg and `cloudflared` on a home computer.

1. Make the test sound, or put your own `.mp3`, `.m4a` or `.m4b` files in
   `books/`. The page shows them by number, never by name.

   ```bash
   ./make-books.sh
   ```

2. Start the server.

   ```bash
   cargo run --release
   ```

3. In a second terminal, start a temporary address. It needs no account and
   no DNS change, and it ends when you stop the command.

   ```bash
   cloudflared tunnel --url http://127.0.0.1:8790
   ```

4. On the phone, open the temporary address followed by the path the server
   printed, such as `https://<name>.trycloudflare.com/<key>/`.

Cloudflare can read the page and the comparison test. Audio in the other
two tests goes straight between the phone and the computer.

## On each phone

Turn off Low Power Mode or Battery Saver first, and note it if you can't.

1. Wait for "Connected". Do the first run on mobile data, with Wi-Fi off, so
   the connection really crosses the internet.
2. Choose **Saved ahead** and tap **Start**. Wait until the page says about
   60 minutes are saved.
3. Lock the phone and leave it for an hour.
4. Unlock it and read the result line: how long you were away, how much
   played and how much was lost.
5. Repeat with **Direct, nothing saved**. Ten minutes is enough if it stops.
6. Repeat with **Ordinary web audio** for ten minutes.
7. Tap **Jump ahead 10 minutes** in each test and check that sound returns.

Tap **Delete saved audio** when you finish. Results collect in
`results.jsonl` on the computer: times, byte ranges, browser version and the
kind of path used, with no titles or addresses.

## Settings

All are environment variables.

| Name                                            | Default                    | Meaning                                              |
| ----------------------------------------------- | -------------------------- | ---------------------------------------------------- |
| `BOOKS`                                         | `books`                    | Folder with the files                                |
| `LISTEN`                                        | `127.0.0.1:8790`           | Where the page is served                             |
| `STUN`                                          | `stun.cloudflare.com:3478` | Finds the outside address; `off` for home Wi-Fi only |
| `TURN_URLS`, `TURN_USERNAME`, `TURN_CREDENTIAL` | none                       | Short-lived TURN access, for **Use TURN only**       |
| `UDP_PORT`                                      | none                       | A UDP port the router forwards here, same number     |
| `RESULTS`                                       | `results.jsonl`            | Where results are added                              |
| `LINK_KEY`                                      | random                     | The secret part of the link                          |

## Checked so far

`node check.js <address>` drives the page in Chromium. It passed on
2026-12-27: all three tests play and jump, saved audio kept playing while the
page did not answer, and audio with nothing saved stopped. That imitates a
paused page. It does not show what a real locked phone does.
