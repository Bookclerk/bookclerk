#!/bin/sh
# Entrypoint of the hosted demo image.
#
# A fresh container copies the library baked at image build time
# (/opt/bookclerk/seeded, see bake-seed.sh) into its files dir, then hands
# the process to bookclerkd, which mints and wraps this container's own
# master.key, records its fingerprint and creates the covers URL key. When
# there is no baked library, or copying it fails, the container seeds live
# as before; a seed failure is logged and bookclerkd starts with whatever
# was written rather than not at all, and the next boot finishes the seed.
set -u

dir=${BOOKCLERK_FILES_DIR:-/config}
template=/opt/bookclerk/seeded
# Written once the library holds the sample data, by either path.
marker="$dir/.demo-seeded"

# Copies the template into a staging dir first, so a failed copy leaves the
# files dir as it was, then moves each entry in, never over one already
# there (a mounted config.toml wins). If a move fails, the entries already
# moved in go back, so the files dir is again as it was.
use_template() {
	staging=$(mktemp -d "$dir/.baked.XXXXXX") || return 1
	moved=""
	ok=0
	if cp -a "$template/." "$staging/"; then
		for entry in "$staging"/* "$staging"/.[!.]*; do
			[ -e "$entry" ] || continue
			name=${entry##*/}
			[ -e "$dir/$name" ] && continue
			if mv "$entry" "$dir/"; then
				moved="$moved $name"
			else
				ok=1
				break
			fi
		done
	else
		ok=1
	fi
	if [ "$ok" -ne 0 ]; then
		# Template entry names have no spaces (see bake-seed.sh).
		for name in $moved; do
			rm -rf "${dir:?}/$name"
		done
	fi
	rm -rf "$staging"
	return "$ok"
}

# Copies the embedding model the image ships into the embedder's models
# dir, which the template holds empty (bake-seed.sh). The library's vectors
# were made with this model, so without it Discover could not rank new
# candidates by similarity; a failed copy is logged and the demo runs on.
place_models() {
	for models in "$dir"/plugin-state/*/data/models; do
		[ -d "$models" ] && [ -d /opt/bookclerk/models ] || continue
		cp -a /opt/bookclerk/models/. "$models/" ||
			echo 'demo: copying the embedding model failed' >&2
	done
}

if [ ! -e "$marker" ] && [ ! -e "$dir/library.db" ] && [ -f "$template/library.db" ]; then
	if use_template; then
		touch "$marker"
		place_models
		echo "demo: starting from the baked library" >&2
	else
		echo "demo: copying the baked library failed; seeding live" >&2
	fi
fi

if [ ! -e "$marker" ]; then
	if /opt/bookclerk/bookclerk-demo-seed; then
		touch "$marker"
	else
		echo 'bookclerk-demo-seed failed; starting without all of the sample data' >&2
	fi
fi

# The demo's own config.toml, unless one is mounted (which then wins whole).
#
# No model downloads: a visitor's container lives for minutes, so it never
# fetches the embedding model (docs/internals/model-packs.md). The image
# ships the default model and the template the library's vectors
# (bake-seed.sh), so Discover ranks with the model from the first page.
#
# Problem reports: the demo Worker passes the collector's address when the
# deploy has one, and the copy then shares redacted reports so the project
# hears about the demo's bugs (docs/server/diagnostics.md).
config=${BOOKCLERK_CONFIG:-$dir/config.toml}
if [ ! -e "$config" ]; then
	{
		printf '[plugins.models]\ndownload = false\n'
		if [ -n "${BOOKCLERK_DIAGNOSTICS_COLLECTOR_URL:-}" ]; then
			printf '\n[diagnostics]\nshare_reports = true\ndemo = true\n'
		fi
	} >"$config" || echo 'demo: could not write config.toml' >&2
fi

exec /opt/bookclerk/bookclerkd
