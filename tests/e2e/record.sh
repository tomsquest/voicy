#!/usr/bin/env bash
# Adds a session of the user's voice to the recordings: the phrases of
# config.jsonc, then talk.txt, read aloud. `voicy learn` records them, but their
# own config, and the voice it learnt, stay as they are.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --quiet
voicy=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/release/voicy
session=$(mktemp -d)
mkdir -p "$session/config/voicy" "$session/tmp" recordings
cp config.jsonc "$session/config/voicy/"

finish() {
    find "$session/tmp" -name '*.wav' -exec mv -t recordings {} +
    rm -r "${session:?}"
    echo "$(find recordings -name '*.wav' | wc -l) recordings in $PWD/recordings"
    if $listening; then "$voicy" start; fi
}
listening=false
if systemctl --user --quiet is-active voicy; then listening=true; fi
trap finish EXIT
if $listening; then "$voicy" stop; fi
xdg-open talk.txt > /dev/null 2>&1 &
echo "For the minute of talk, at the end, read $PWD/talk.txt aloud."
XDG_CONFIG_HOME="$session/config" XDG_DATA_HOME="$session/data" TMPDIR="$session/tmp" \
    "$voicy" learn
