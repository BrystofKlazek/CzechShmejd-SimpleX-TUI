#!/usr/bin/env bash
# Launch the official SimpleX binary, not a new server. Run on your PC.
set -euo pipefail
umask 077
mode=${1:-run}
profile=${2:-test}
base=${SX_TUI_HOME:-"$HOME/.local/share/cechsmejd-tui"}
port=${SX_TUI_PORT:-5225}
mkdir -p "$base" "$base/profile" "$base/files" "$base/tmp"
chmod 700 "$base" "$base/profile" "$base/files" "$base/tmp"
if [[ $(stat -c %d "$base/files") != $(stat -c %d "$base/tmp") ]]; then
    echo 'Temporary and attachment directories are on different filesystems.' >&2
    exit 1
fi
case "$profile" in
    test) db=( -d "$base/profile/simplex" ) ;;
    existing) db=(); echo 'Using your normal SimpleX profile. Quit every other SimpleX client using it first.' >&2 ;;
    *) echo 'Usage: ./backend.sh [init|run] [test|existing]' >&2; exit 2 ;;
esac
command -v simplex-chat >/dev/null || { echo 'simplex-chat not found in PATH' >&2; exit 1; }
args=( "${db[@]}" --temp-folder "$base/tmp" --files-folder "$base/files" )
case "$mode" in
    init) exec simplex-chat "${args[@]}" ;;
    run)
        echo "Starting unauthenticated LOCAL API on port $port. Never publish/forward it." >&2
        exec simplex-chat "${args[@]}" -p "$port" ;;
    *) echo 'Usage: ./backend.sh [init|run] [test|existing]' >&2; exit 2 ;;
esac
