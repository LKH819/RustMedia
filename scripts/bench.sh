#!/bin/bash
# Measures how long files take to open on a Mac, as bench.ps1 does on Windows. Medians of 10 runs of the release program (build it
# with scripts/build.sh).
#   scripts/bench.sh FILE [THEN]     FILE is opened with the program not running, THEN after that in the same, running program
set -euo pipefail
file=$1
then=${2:-}
program=${RUSTMEDIA:-$(cd "$(dirname "$0")/.." && pwd)/target/release/rustmedia}
arguments=(--mute --timings --exit-after-first-frame)
if [ -n "$then" ]; then arguments+=(--then "$then"); fi
# (one run before counting, so the files and the program are in the cache for every counted run)
for run in $(seq 0 "${RUNS:-10}"); do
    "$program" "${arguments[@]}" "$file" | sed "s/^/$run\t/"
done | awk -F'\t' '
    $1 == 0 || $2 !~ /  [0-9.]+ ms$/ { next }
    $1 != run { run = $1; part = "cold"; start = 0; seen = 0 }
    {
        # A cold start counts from when the process was made, a second file from when it was asked for.
        split($2, words, "  "); time = words[2] + 0
        if (words[1] == "requested" && ++seen == 2) { part = "running"; start = time }
        key = part "  " words[1]
        if (!(key in count)) order[++keys] = key
        value[key, ++count[key]] = time - start
    }
    END {
        for (k = 1; k <= keys; k++) {
            key = order[k]; n = count[key]
            for (i = 1; i <= n; i++) sorted[i] = value[key, i]
            for (i = 2; i <= n; i++) for (j = i; j > 1 && sorted[j - 1] > sorted[j]; j--) { t = sorted[j]; sorted[j] = sorted[j - 1]; sorted[j - 1] = t }
            middle = n % 2 ? sorted[(n + 1) / 2] : (sorted[n / 2] + sorted[n / 2 + 1]) / 2
            printf "%-28s %7.1f ms   (%.1f to %.1f)\n", key, middle, sorted[1], sorted[n]
        }
    }'
