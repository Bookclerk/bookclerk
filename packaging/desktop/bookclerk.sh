#!/bin/sh
# /usr/bin/bookclerk in the desktop app's Debian package. The command sits
# with the app's helpers, which it looks for beside itself.
exec /usr/lib/Bookclerk/runtime/bookclerk "$@"
