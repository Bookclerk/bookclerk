#!/bin/sh
# Bakes the seeded library the hosted demo image ships, at image build time
# (the `seeded` stage of packaging/demo/Dockerfile), so a visitor's container
# copies it instead of seeding at boot. Runs as the bookclerk user, with
# network access, with BOOKCLERK_FILES_DIR pointing at an empty template dir.
#
#   1. bookclerk-demo-seed adds Sam, his books, wishlist and offline branch,
#      what he and the visitor have listened to, and approves and deploys
#      the storefronts. It also
#      adds the visitor's Owner account (public password, no ticket or
#      session). bookclerk-demo-seed --fill-pages then asks the storefronts
#      for the biographies, pictures and first books of those books'
#      authors and series, which bookclerkd would otherwise read while the
#      visitor waits on the page.
#   2. bookclerkd runs until it has replayed the seed's events, downloaded
#      the default embedding model into the embedder's data dir (verified
#      against the digests pinned in the plugin package), embedded the
#      library with it and stored Sam's Discover shelves ranked on those
#      vectors, then stops. bookclerk-demo-seed --queue-visitor-fetch then
#      queues the visitor's fetch, and bookclerkd runs again until the
#      visitor's shelves are stored too (after Sam's, so the visitor's
#      fetch reuses Sam's cached store answers). The vectors ship in the template and the model
#      beside it (step 5), so a container neither downloads the model nor
#      embeds the library.
#   3. With bookclerkd stopped, bookclerk-demo-seed --list-covers lists the
#      pictures a new session's first pages show (the visitor's Discover
#      shelves, the Library, its authors); bookclerkd then runs again while
#      bookclerk-demo-seed --bake-covers requests each one, so the cover
#      cache ships with them and a container does not download them while
#      the visitor waits. Both this and --queue-visitor-fetch first join the
#      authors, narrators, series and books the bookclerkd before them left
#      in several rows, so a session starts with one of each. The cache is keyed by image URL, not by the
#      signing key step 4 deletes, so the entries stay valid.
#   4. bookclerk-demo-seed --bake-finish strips this install's own state:
#      the library secret fingerprint, leases, heartbeats and delivery
#      timings in the library
#      (refusing a library that holds any sealed secret or session), and
#      master.key, the covers URL key, plugin sessions and logs on disk.
#   5. The model's files move out of the template into
#      $BOOKCLERK_DEMO_MODELS_OUT, which the image ships as
#      /opt/bookclerk/models and boot.sh copies back into the embedder's
#      data dir. They are a layer of their own that way, so a seed refresh
#      (Dockerfile.refresh) neither downloads them again nor adds a second
#      copy to the image: it starts from the models the image holds.
#   6. The check below fails the build if any secret file is left.
#   7. bookclerkd starts once more from a copy of the template in another
#      folder, as a container does; the build fails if a plugin does not
#      start there. The copy is deleted.
#
# The node identity (node-identity.json: node_id and library_id) is baked
# too, so every demo container shares the same two ids. That is acceptable:
# each visitor's container is a VM and library of its own that never joins
# a library, the ids carry no secret (the library secret is the per-container
# master.key), and the baked plugin deployments are keyed by the node id, so
# a new id would orphan them. The ids also appear in the diagnostics reports
# the copies send, where every demo shares them.
set -eu

dir=${BOOKCLERK_FILES_DIR:?BOOKCLERK_FILES_DIR must name the template dir}

# The bake downloads the embedding model, which a host does by default; a
# container never does (see boot.sh), so the template must hold it. The
# config file is removed below so none ships: a container writes its own.
bake_config=${BOOKCLERK_CONFIG:-$dir/config.toml}
: >"$bake_config"

# A refresh: the image already holds the model, and its template names the
# embedder's models dir, so put the files there and nothing is downloaded.
# The host accepts them only when they are the pinned ones.
shipped_models=/opt/bookclerk/models
for old_models in /opt/bookclerk/seeded/plugin-state/*/data/models; do
	[ -d "$old_models" ] && [ -d "$shipped_models" ] || continue
	place=$dir${old_models#/opt/bookclerk/seeded}
	mkdir -p "$place"
	cp -a "$shipped_models/." "$place/" ||
		echo "bake-seed: could not reuse the image's model; downloading it" >&2
done

# The visitor's password is public (the demo banner shows it) and must match
# VISITOR_PASSWORD in tools/demo/src/lifecycle.ts; a test in
# crates/bookclerk-demo-seed checks both. It reaches the seed in its
# environment only, never on argv.
BOOKCLERK_DEMO_VISITOR_PASSWORD=bookclerk-demo /opt/bookclerk/bookclerk-demo-seed

# Before bookclerkd starts: the pages filled here are not due again, so its
# own fill does not list every book of every author, and the books pooled
# here are embedded with the rest. Best effort: a page left out is read by
# the container whose visitor opens it.
/opt/bookclerk/bookclerk-demo-seed --fill-pages ||
	echo "bake-seed: filling author and series pages failed; containers fill them" >&2

# A token for this build step only: it lives in the environment of
# bookclerkd and the CLI, never on argv or on disk, and the daemon does not
# seal an environment token. No auth password: the key it would wrap is
# deleted below.
BOOKCLERK_OPERATOR_TOKEN=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
export BOOKCLERK_OPERATOR_TOKEN

# Starts bookclerkd in the background and waits until it answers; fails
# when it does not answer within 120 s (the daemon may still be running).
start_daemon() {
	/opt/bookclerk/bookclerkd &
	daemon=$!
	trap 'kill "$daemon" 2>/dev/null || true' EXIT
	waited=0
	until bookclerk daemon status >/dev/null 2>&1; do
		waited=$((waited + 1))
		if [ "$waited" -gt 120 ]; then
			echo "bake-seed: bookclerkd did not answer within 120 s" >&2
			return 1
		fi
		sleep 1
	done
}

# Stops the bookclerkd start_daemon started.
stop_daemon() {
	kill -TERM "$daemon" 2>/dev/null || true
	wait "$daemon" || true
	trap - EXIT
}

start_daemon || exit 1

# Done when the library is embedded with the model (a discover_embed job
# succeeded and reports the model's vectors serve; the daemon queues it once
# the model is installed), a Discover ranking succeeded on a model's vectors
# and no job is pending or running, three checks in a row. A ranking names
# the vectors it read in its summary: one that ran before the embedding
# says `vectors=local-hash-v1` (the stand-in) and does not count; the
# embedding queues the ranking again, and that later one stores the shelves
# ranked on the model's vectors. Past the cap the bake keeps what is stored
# only when such a ranking finished (a container recomputes the rest after
# it starts); otherwise the build fails below.
waited=0
quiet=0
embedded=0
ranked=0
while [ "$quiet" -lt 3 ]; do
	# A failed query says nothing about the jobs, so it is never an idle
	# check.
	if ! jobs=$(bookclerk daemon jobs 2>/dev/null); then
		jobs='status=running (job list unavailable)'
	fi
	if printf '%s\n' "$jobs" |
		grep 'kind=discover_embed status=succeeded' | grep -q 'serving=true'; then
		embedded=1
	fi
	if printf '%s\n' "$jobs" |
		grep 'kind=discover_feed status=succeeded' |
		grep ' vectors=' | grep -Evq ' vectors=(none|local-hash-v1)( |$)'; then
		ranked=1
	fi
	if [ "$embedded" -eq 1 ] && [ "$ranked" -eq 1 ] &&
		! printf '%s\n' "$jobs" | grep -Eq 'status=(pending|running)'; then
		quiet=$((quiet + 1))
	else
		quiet=0
	fi
	waited=$((waited + 1))
	if [ "$waited" -gt 420 ]; then
		echo "bake-seed: Discover still busy after 420 s" >&2
		break
	fi
	sleep 1
done

stop_daemon

# The demo's Discover and search need the model: without it every container
# would quietly fall back to the stand-in ranking, so the build fails and
# the deployed demo stays as it is.
model=$(find "$dir/plugin-state" -path '*/data/models/*/model.json' -print 2>/dev/null | head -n 1)
if [ -z "$model" ] || [ "$embedded" -ne 1 ]; then
	echo "bake-seed: the embedding model was not installed, or the library was not embedded with it" >&2
	exit 1
fi
if [ "$ranked" -ne 1 ]; then
	echo "bake-seed: no Discover ranking finished on the model's vectors" >&2
	exit 1
fi

# Step 2, second half: the visitor's shelves. Their fetch runs only now,
# after Sam's, so it reads Sam's store answers from the day's call cache
# (a cached answer costs none of a fetch's call budget) and spends its
# budget on new calls, as a container's fetch at boot did; fetched beside
# Sam's, both shared a cold cache and the visitor got about half the pool.
# Done when a ranking of the visitor's subject succeeded on the model's
# vectors and no job is pending or running, three checks in a row. Past
# the cap the bake keeps what is stored only when such a ranking finished,
# as for Sam's (a container finishes the rest after it starts); otherwise
# the build fails, since the visitor would land on empty shelves.
if ! visitor=$(/opt/bookclerk/bookclerk-demo-seed --queue-visitor-fetch); then
	echo "bake-seed: could not queue the visitor's Discover fetch" >&2
	exit 1
fi
start_daemon || exit 1
waited=0
quiet=0
visitor_ranked=0
while [ "$quiet" -lt 3 ]; do
	# A failed query says nothing about the jobs, so it is never an idle
	# check.
	if ! jobs=$(bookclerk daemon jobs 2>/dev/null); then
		jobs='status=running (job list unavailable)'
	fi
	if printf '%s\n' "$jobs" |
		grep 'kind=discover_feed status=succeeded' | grep -F "subject=$visitor " |
		grep ' vectors=' | grep -Evq ' vectors=(none|local-hash-v1)( |$)'; then
		visitor_ranked=1
	fi
	if [ "$visitor_ranked" -eq 1 ] &&
		! printf '%s\n' "$jobs" | grep -Eq 'status=(pending|running)'; then
		quiet=$((quiet + 1))
	else
		quiet=0
	fi
	waited=$((waited + 1))
	if [ "$waited" -gt 420 ]; then
		echo "bake-seed: the visitor's Discover still busy after 420 s" >&2
		break
	fi
	sleep 1
done
stop_daemon
if [ "$visitor_ranked" -ne 1 ]; then
	echo "bake-seed: no Discover ranking of the visitor finished on the model's vectors" >&2
	exit 1
fi

# Step 5, first half: copy the model out. It stays in the template until
# the covers are baked, so the bookclerkd that serves them finds it there
# and does not download it again.
models_dir=${model%/*/model.json}
if [ -n "${BOOKCLERK_DEMO_MODELS_OUT:-}" ]; then
	cp -a "$models_dir/." "$BOOKCLERK_DEMO_MODELS_OUT/"
fi

# Bake the covers (step 3). Best effort: a cover that fails is fetched by
# the container that first shows it.
covers=$(mktemp)
if ! /opt/bookclerk/bookclerk-demo-seed --list-covers "$covers"; then
	echo "bake-seed: listing covers failed; containers fetch them" >&2
elif ! start_daemon; then
	echo "bake-seed: bookclerkd did not restart; containers fetch the covers" >&2
	stop_daemon
else
	listen=${BOOKCLERK_DAEMON_LISTEN:-127.0.0.1:8787}
	listen=${listen%%,*}
	/opt/bookclerk/bookclerk-demo-seed --bake-covers "$covers" "http://127.0.0.1:${listen##*:}" ||
		echo "bake-seed: baking covers failed; containers fetch them" >&2
	stop_daemon
fi
rm -f "$covers"
unset BOOKCLERK_OPERATOR_TOKEN

# Step 5, second half: no bookclerkd runs again, so empty the template's
# models dir. The empty dir stays: it tells boot.sh (and the next refresh)
# where the files go.
rm -rf "$models_dir"
mkdir -p "$models_dir"

/opt/bookclerk/bookclerk-demo-seed --bake-finish
rm -f "$bake_config"

# Nothing that belongs to one container may ship in the template.
leftover=$(find "$dir" \( -name master.key -o -name token.key -o -name 'session-*' \) -print)
if [ -n "$leftover" ]; then
	echo "bake-seed: refusing to bake, these must not ship:" >&2
	printf '%s\n' "$leftover" >&2
	exit 1
fi
test -f "$dir/library.db"

# A container runs from a copy of the template in another folder, as a
# library somebody moved does. Start one here, and ship no template whose
# plugins need the folder it was baked in. The kept describe answers are
# left out of the copy, so every plugin really starts.
moved=$(mktemp -d)
cp -a "$dir/." "$moved/"
rm -rf "$moved/cache/plugin-describe"
printf '[plugins.models]\ndownload = false\n' >"$moved/config.toml"
BOOKCLERK_FILES_DIR=$moved
BOOKCLERK_CONFIG=$moved/config.toml
BOOKCLERK_OPERATOR_TOKEN=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
export BOOKCLERK_FILES_DIR BOOKCLERK_CONFIG BOOKCLERK_OPERATOR_TOKEN
moved_log=$(mktemp)
moved_ok=1
start_daemon >"$moved_log" 2>&1 || moved_ok=0
stop_daemon
unset BOOKCLERK_OPERATOR_TOKEN
if grep -F 'plugin did not start' "$moved_log" >&2; then
	moved_ok=0
fi
if [ "$moved_ok" -ne 1 ]; then
	tail -n 40 "$moved_log" >&2
	echo "bake-seed: the baked library does not run from another folder" >&2
	exit 1
fi
rm -rf "$moved" "$moved_log"
echo "bake-seed: baked $(du -sk "$dir" | cut -f1) KiB"
