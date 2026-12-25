#!/bin/bash
# Runs the full-text test in the gap after the 300,000-book runs, when the passages are there.
cd "$(dirname "$0")" || exit 1
until grep -q PG-DONE logs/pg.log; do sleep 30; done
./run.sh fulltext.py final-q4-300k
