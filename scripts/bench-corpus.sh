#!/bin/sh
# Replays the retrieval benchmark on one of the
# public corpora (bench/corpora/<name>), on a copy so that the repository stays
# clean. Needs the release build (`cargo build --release --examples`) and the
# default model in ~/.kept/models. Queries come from bench/corpora/<name>/bench-queries.json.
#
#   scripts/bench-corpus.sh large
#   scripts/bench-corpus.sh small
set -eu
name="${1:?corpus name: large or small}"
here="$(cd "$(dirname "$0")/.." && pwd)"
src="$here/bench/corpora/$name"
root="${TMPDIR:-/tmp}/kept-bench-$name"
rm -rf "$root" && mkdir -p "$root"
cp -R "$src"/. "$root"/
mkdir -p "$root/.kept"
cp "$src/bench-queries.json" "$root/.kept/bench-queries.json"
export KEPT_ROOT="$root" KEPT_NO_DAEMON=1 KEPT_LEARN=0
unset KEPT_QUESTIONS_CMD
echo "# corpus $name: $(find "$src" -name '*.md' | wc -l | tr -d ' ') notes, $(du -sk "$src" | cut -f1) KB"
"$here/target/release/kept" import | head -1
"$here/target/release/kept" index | tail -1
echo
"$here/target/release/examples/bench" | grep -v missed
echo
KEPT_WORDS=0 "$here/target/release/examples/bench" | grep -v missed | sed 's/^# model/# meaning only, model/'
echo
KEPT_LEXICAL=1 "$here/target/release/examples/bench" | grep -v missed | sed 's/^# model/# words only, model/'
