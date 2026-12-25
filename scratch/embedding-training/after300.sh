#!/bin/bash
# When the 300,000-book runs are done: stops the pipeline at a safe point, runs the full-text test, starts it again.
cd "$(dirname "$0")" || exit 1
P=$1  # process id of pipeline.sh
until grep -q RUNS-300K-DONE logs/pipeline.log; do sleep 20; done
if [ "$(ps -o args= -p "$P")" = "/bin/bash ./pipeline.sh" ]; then
  R=$(pgrep -P "$P"); kill "$P"; for r in $R; do C=$(pgrep -P "$r"); kill "$r" $C; done; sleep 20  # vectors are saved in blocks and go on from the last one
fi
timeout 10800 ./run.sh fulltext.py final-q4-300k > logs/fulltext.log 2>&1
echo "exit $?" >> logs/fulltext.log
setsid nohup ./pipeline.sh >> logs/pipeline.log 2>&1 < /dev/null &
