# Install, update and remove

This page shows how to put Bookclerk on each system, keep it running, move to
a newer version, go back to the earlier one, and take it off again. Your
library stays through all of them unless you delete it yourself.

> [!NOTE]
> Bookclerk has no release yet, so there is no installer to download. Build
> the packages yourself (see
> [Local packaging](../contributing/packaging.md#local-packaging-current-osarch)),
> or use the `edge` [Docker image](#docker). Packages are not signed yet, so
> Windows and macOS warn before the first start.

## Choose a package

| You have | Use | What runs |
| --- | --- | --- |
| Windows, macOS or a Linux desktop | The [desktop app](#desktop-app) | A window, and a tray icon once it is a branch |
| A Debian or Ubuntu computer without a screen | The [server package](#server-package) | A systemd service |
| Docker, Podman or Kubernetes | The [image](#docker) | A container |
| Any other system the [archive](#platform-archive) is built for | The platform archive | `bookclerkd`, started by you |

A computer holds one install: the server package and the desktop app's `.deb`
replace each other.

### Check what you downloaded

A release lists the digest of each of its files in `SHA256SUMS`, and each file
has a provenance attestation that says which commit it was built from.

1. Put `SHA256SUMS` beside the file, and compare them. Keep the name the file
   was downloaded with, since the list goes by it:

   ```sh
   grep '  <file>$' SHA256SUMS | sha256sum --check
   ```

   It must print the file's name and `OK`. On macOS, put `shasum -a 256` in
   place of `sha256sum`. On Windows, compare the line for your file with what
   `Get-FileHash <file>` prints in PowerShell; upper and lower case are the
   same.

2. Check where it was built, with the [GitHub CLI](https://cli.github.com/):

   ```sh
   gh attestation verify <file> --repo Bookclerk/bookclerk
   ```

Each `.cdx.json` file of a release is a bill of materials: the software in the
packages for that system, for tools that look for known vulnerabilities. The
same file is `SBOM.cdx.json` in every install, beside `LICENSE`.

## Before you update

An update keeps your library where it is. Make a way back first, with the
version you run now:

1. Make a recovery point of the database:

   ```sh
   bookclerk db backup create --path ./before-update.tar.gz
   ```

2. Keep a copy of the library's key. See
   [Before you update](backups.md#before-you-update) for the one your install
   uses.

The desktop app brings the `bookclerk` command along. After the Windows
installer or the `.deb`, type it as shown. The other packages don't put it
where a terminal finds it, here and for the restore below:

- **macOS:** put `/Applications/Bookclerk.app/Contents/MacOS/bookclerk-desktop cli`
  in place of `bookclerk`.
- **AppImage:** put `./Bookclerk_<version>_amd64.AppImage cli` in place of
  `bookclerk`.
- **Platform archive:** put `BOOKCLERK_FILES_DIR=/srv/bookclerk ./bookclerk` in
  place of `bookclerk`, with your own files folder, and run it in the folder
  you unpacked. For Windows, see [Platform archive](#platform-archive).

The server package needs `sudo bookclerk` and a path the `bookclerk` user can
write, such as `/var/lib/bookclerk/before-update.tar.gz`. In Docker, run the
command in the container and write to `/config`:
`docker exec bookclerk bookclerk db backup create --path /config/before-update.tar.gz`.

> [!WARNING]
> Before the first release, two builds can lay out the database differently.
> The newer one then refuses to open the library and changes nothing in it.
> See [Updating Bookclerk](backups.md#updating-bookclerk).

## Going back to an earlier version

Each system's section below says how to put the earlier version back. What
happens to the library depends on what the newer version did to it:

- **The database layout did not change.** The earlier version opens the
  library as the newer one left it.
- **It changed.** The earlier version refuses to open the library. It also
  refuses to restore over it, because it can't tell what the newer version
  added. Give it an empty place first:

  1. Stop Bookclerk.
  2. Move the changed database out of the
     [files folder](#install-the-desktop-app): `library.db` and every file
     whose name starts with `library.db-`. Leave the rest, above all
     `master.key`. If you gave the database
     [another path](database.md#configure-the-database), move that file and
     its `-` files instead. With PostgreSQL, create a new empty database instead and
     [point Bookclerk at it](database.md).
  3. Restore the recovery point you made before the update, with the earlier
     version:

     ```sh
     bookclerk db restore --from ./before-update.tar.gz
     ```

  4. A restore also
     [brings back old access](backups.md#a-restore-brings-back-old-access):
     passwords, people and sign-ins you removed since. If others can reach
     your server, keep them out, for example with your firewall or reverse
     proxy, until you have gone through those steps.
  5. Start Bookclerk. Once your books are there, delete the files you moved.

A restore replaces the database, so what happened since the update is gone from
it. Your book files stay. An earlier version leaves out a plugin that only the
newer one understands, and says so in its log.

## Desktop app

### Install the desktop app

1. Install the package for your system:

   - **Windows:** run `Bookclerk_<version>_x64-setup.exe`. It installs for you
     alone and needs no administrator.
   - **macOS:** open `Bookclerk_<version>_aarch64.dmg` and drag **Bookclerk**
     to **Applications**.
   - **Debian or Ubuntu:** run
     `sudo apt install ./Bookclerk_<version>_amd64.deb`.
   - **Another Linux desktop:** make the AppImage executable with
     `chmod +x Bookclerk_<version>_amd64.AppImage`. It needs FUSE 2
     (`libfuse2`).

2. Open **Bookclerk**. While packages are unsigned, Windows asks you to confirm
   an unknown publisher. On macOS, choose **Open Anyway** under **System
   Settings → Privacy & Security** after the first try.
3. Choose **Start a new library** or **Join a library**.

A computer with a library of its own, or one that joins as a branch, keeps
running in the tray and starts when you sign in. To stop that, turn off **Start
at sign-in** in the tray.

The library is in your own files folder, not in the app:

| System | Files folder |
| --- | --- |
| Windows | `%APPDATA%\Bookclerk\bookclerk\data` |
| macOS | `~/Library/Application Support/app.Bookclerk.bookclerk` |
| Linux | `~/.local/share/bookclerk` |

### Update the desktop app

1. [Prepare](#before-you-update), then quit Bookclerk from its tray icon.
2. Install the newer package the same way. On macOS, replace the app in
   **Applications**. For an AppImage, replace the file.
3. Open **Bookclerk** and check that your books are there.

### Put an earlier app back

Quit Bookclerk and install the earlier package over the newer one. On Debian
and Ubuntu, `apt` needs to be told that you mean it:

```sh
sudo apt install --allow-downgrades ./Bookclerk_<version>_amd64.deb
```

Then see [Going back to an earlier version](#going-back-to-an-earlier-version).

### Remove the desktop app

1. If Bookclerk has a tray icon, turn off **Start at sign-in** there, then quit
   it.
2. Remove the app:

   - **Windows:** **Settings → Apps → Installed apps → Bookclerk →
     Uninstall**.
   - **macOS:** move **Bookclerk** from **Applications** to the Trash.
   - **Debian or Ubuntu:** `sudo apt remove bookclerk`.
   - **AppImage:** delete the file.

3. The files folder stays. Delete it only if you want the library gone for
   good.

> [!CAUTION]
> The files folder holds the library's key, and the books too unless you chose
> another folder for them. Nothing can bring the key back.

## Server package

### Install the server package

```sh
sudo apt install ./bookclerk-server_<version>_amd64.deb
sudo bookclerk login
```

The service starts at once, and again with the computer. The second command
prints the link that finishes the setup. See
[Install the server package](operations.md#install-the-server-package) for the
steps on a server you reach over SSH.

### Run the service

| To | Run |
| --- | --- |
| See whether it runs | `systemctl status bookclerkd` |
| Ask whether it answers | `sudo bookclerk daemon health` |
| Read its log | `sudo journalctl -u bookclerkd` |
| Restart it | `sudo systemctl restart bookclerkd` |
| Stop it, also after a restart of the computer | `sudo systemctl disable --now bookclerkd` |

### Update the server package

1. [Prepare](#before-you-update).
2. Install the newer package. It restarts the service:

   ```sh
   sudo apt install ./bookclerk-server_<version>_amd64.deb
   ```

3. Check that it answers with `sudo bookclerk daemon health`.

### Put an earlier server package back

1. Install the earlier package:

   ```sh
   sudo apt install --allow-downgrades ./bookclerk-server_<version>_amd64.deb
   ```

2. If the service does not come up and its log says that the database is newer,
   set the database aside, restore the recovery point, and start the service:

   ```sh
   sudo systemctl stop bookclerkd
   sudo install -d -o bookclerk -g bookclerk -m 0700 /var/lib/bookclerk/newer-database
   sudo sh -c 'mv /var/lib/bookclerk/library.db* /var/lib/bookclerk/newer-database/'
   sudo bookclerk db restore --from /var/lib/bookclerk/before-update.tar.gz
   sudo systemctl start bookclerkd
   ```

   Read [Going back to an earlier version](#going-back-to-an-earlier-version)
   first: it says what to do about old access, a database at another path, and
   PostgreSQL.

### Remove the server package

```sh
sudo apt remove bookclerk-server
```

The service stops. `/var/lib/bookclerk` stays, even after `apt purge`: it holds
the library, its key and maybe the books. Delete that folder yourself if you
want them gone for good.

## Docker

### Install the container

```sh
docker run -d --name bookclerk --restart unless-stopped \
  -v bookclerk-config:/config -v bookclerk-data:/data \
  -e BOOKCLERK_DAEMON_LISTEN=0.0.0.0:8787 -p 127.0.0.1:8787:8787 \
  ghcr.io/bookclerk/bookclerk:edge
docker exec bookclerk bookclerk daemon token
```

The second command prints the token that unlocks the new library. Enter it in the
[web app](http://localhost:8787) at `http://localhost:8787`. Give the library's key
a password as well: see [Run it](operations.md#run-it).

> [!IMPORTANT]
> Keep the whole `docker run` command you use, with every `-v` and `-e`. Each
> update needs it again. A container without the password file, for example,
> can't open the library.

### Health check

The image checks itself: `docker ps` says `healthy` once `bookclerkd` answers,
and `unhealthy` when it stops answering. Docker only reports it; use it from
Compose to start another service after Bookclerk:

```yaml
depends_on:
  bookclerk:
    condition: service_healthy
```

Kubernetes ignores an image's health check. Give it the same command:

```yaml
readinessProbe:
  exec:
    command: ["bookclerk", "daemon", "health"]
  periodSeconds: 30
  timeoutSeconds: 10
```

### Update the container

1. [Prepare](#before-you-update), and note the image you run now:

   ```sh
   docker inspect --format '{{.Image}}' bookclerk
   ```

   This is the image of the running container, whatever its tag names by now.

2. Pull the newer image and replace the container. The volumes stay:

   ```sh
   docker pull ghcr.io/bookclerk/bookclerk:edge
   docker stop bookclerk && docker rm bookclerk
   ```

3. Run your own `docker run` command again, with the same volumes, password file
   and settings.

### Put an earlier image back

Replace the container the same way, with the image you noted
(`sha256:…`) in place of `ghcr.io/bookclerk/bookclerk:edge`.

If it stops at once and `docker logs bookclerk` says that the database is newer,
set the database aside and restore the recovery point. Both commands below use
the volume `bookclerk-config`. If your own `docker run` command has something
else before `:/config`, such as `/srv/bookclerk`, put that in its place:

1. Remove the stopped container, and move the database:

   ```sh
   docker rm --force bookclerk
   docker run --rm -v bookclerk-config:/config --entrypoint sh <earlier image> \
     -c 'mkdir -p /config/newer-database && mv /config/library.db* /config/newer-database/'
   ```

2. Restore with the earlier image. Add the password file and its variable if
   your own command has them (leave both lines out if it does not). Also add
   every `BOOKCLERK_DATABASE_…` variable, secret file and `--network` your own
   command has. Without them, a library in PostgreSQL would be restored into a
   new SQLite file:

   ```sh
   docker run --rm -v bookclerk-config:/config \
     -v ~/.config/bookclerk-secrets/auth-password:/run/secrets/bookclerk-auth-password:ro \
     -e BOOKCLERK_AUTH_PASSWORD_FILE=/run/secrets/bookclerk-auth-password \
     --entrypoint bookclerk \
     <earlier image> db restore --from /config/before-update.tar.gz
   ```

3. Run your own `docker run` command with the earlier image.

Read [Going back to an earlier version](#going-back-to-an-earlier-version)
first: it says what to do about old access, a database at another path, and
PostgreSQL.

### Remove the container

```sh
docker stop bookclerk && docker rm bookclerk
```

The volumes stay. `docker volume rm bookclerk-config bookclerk-data` deletes
the library, its key and the books for good.

## Platform archive

`bookclerk-platform-<version>-<target>` holds the same programs for any use:
`tar.gz` for Linux and macOS, `zip` for Windows. It installs nothing.

1. Unpack it into a folder of its own. Keep the files together: `bookclerkd`
   looks for its helpers and plugins beside itself.
2. Choose where the library lives and start it:

   ```sh
   BOOKCLERK_FILES_DIR=/srv/bookclerk ./bookclerkd
   ```

3. In another terminal, print the sign-in link:

   ```sh
   BOOKCLERK_FILES_DIR=/srv/bookclerk ./bookclerk login
   ```

On Windows, set the folder first in each PowerShell window. Every `bookclerk`
command on this page then runs as `.\bookclerk.exe`:

```powershell
$env:BOOKCLERK_FILES_DIR = 'C:\Bookclerk'
.\bookclerkd.exe
```

```powershell
$env:BOOKCLERK_FILES_DIR = 'C:\Bookclerk'
.\bookclerk.exe login
```

To run it as a service on Linux, see
[Set up the service by hand](operations.md#set-up-the-service-by-hand).

To update, [prepare](#before-you-update), stop `bookclerkd`, unpack the newer
archive into a new folder, and start it from there with the same files folder.
To go back, start the earlier one again. If it refuses to open the library, see
[Going back to an earlier version](#going-back-to-an-earlier-version). To
remove it, delete the folder you unpacked. The files folder stays.

## Next steps

- [Running Bookclerk](operations.md): addresses, sign-in, TLS and logs.
- [Security checklist](security.md): before others can reach the server.
- [Backups, updates, import and export](backups.md): what a recovery point
  holds.
- [Release packaging](../contributing/packaging.md): how the packages are
  built and tested.
