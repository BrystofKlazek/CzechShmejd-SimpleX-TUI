#!/usr/bin/env bash
# Start the official SimpleX Chat backend for ČechŠmejd TUI. Run on your PC, not on a server.
#
#   ./backend.sh init            create/configure the separate profile (interactive official CLI)
#   ./backend.sh run             run the local API for the TUI (keep this terminal open)
#   ./backend.sh run existing    use your normal profile (~/.simplex) instead; see README first
#   ./backend.sh check           only run the safety checks
#
# Environment: SX_TUI_HOME (default ~/.local/share/cechsmejd-tui), SX_TUI_PORT (default 5225).
# Optional, init only: SX_TUI_SMP / SX_TUI_XFTP = server URIs used for that first session,
# so a new profile never touches preset servers. They contain passwords and are visible to
# other local users in the process list while init runs; leave them unset on shared machines.
set -euo pipefail
umask 077

mode=${1:-run}
profile=${2:-separate}
base=${SX_TUI_HOME:-"$HOME/.local/share/cechsmejd-tui"}
port=${SX_TUI_PORT:-5225}
files="$base/files"
tmp="$base/tmp"

die() { echo "backend.sh: $*" >&2; exit 1; }
usage() { sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//' >&2; exit 2; }

[[ $(id -u) -ne 0 ]] || die "do not run as root"
command -v simplex-chat >/dev/null || die "simplex-chat not found in PATH (install the official CLI)"

case "$profile" in
    separate|test) db="$base/profile/simplex" ;;
    existing) db="$HOME/.simplex/simplex_v1" ;;
    *) usage ;;
esac

mkdir -p "$base" "$base/profile" "$files" "$tmp"
chmod 700 "$base" "$base/profile" "$files" "$tmp"

# The backend decrypts downloads in its temp folder and then *renames* them into the files
# folder. rename() fails across filesystems, mount points and Btrfs subvolumes
# ("Invalid cross-device link"). Probe with a real rename, not by comparing device numbers.
probe="$tmp/.rename-probe.$$"
: > "$probe"
if mv --help 2>/dev/null | grep -q -- '--no-copy'; then
    mv --no-copy "$probe" "$files/" 2>/dev/null && moved=1 || moved=0
else
    ln "$probe" "$files/" 2>/dev/null && moved=1 || moved=0  # link() has the same EXDEV rule
fi
rm -f "$probe" "$files/$(basename "$probe")"
[[ $moved -eq 1 ]] || die "cannot rename from $tmp to $files (different filesystem, mount or
Btrfs subvolume). Set SX_TUI_HOME to a directory where both can live on one filesystem."

# Two backends on one database corrupt each other. Look for any process holding it open.
holder=$(find /proc/[0-9]*/fd -maxdepth 1 \( -lname "${db}_chat.db" -o -lname "${db}_agent.db" \) \
    -print -quit 2>/dev/null || true)
if [[ -n $holder ]]; then
    pid=${holder#/proc/}; pid=${pid%%/*}
    die "database ${db}_chat.db is already open by process $pid ($(tr '\0' ' ' < "/proc/$pid/cmdline" | cut -c1-60)). Quit it first."
fi

if command -v ss >/dev/null && ss -ltnH "sport = :$port" | grep -q .; then
    die "port $port is already in use. Is another backend running? Choose another with SX_TUI_PORT."
fi

args=( -d "$db" --temp-folder "$tmp" --files-folder "$files" )

case "$mode" in
    check)
        echo "OK: profile $db, files $files, temp $tmp, port $port"
        ;;
    init)
        [[ $profile == existing ]] && die "init is only for the separate profile"
        [[ -n ${SX_TUI_SMP:-} ]] && args+=( -s "$SX_TUI_SMP" )
        [[ -n ${SX_TUI_XFTP:-} ]] && args+=( --xftp-server "$SX_TUI_XFTP" )
        cat >&2 <<EOF
Starting the official SimpleX CLI for the profile in $base/profile.
1. Choose a display name when asked (if this is a new profile).
2. Add your own servers (fingerprint and password from your server setup):
     /smp test smp://FINGERPRINT:PASSWORD@smp.example.org:5223
     /smp smp://FINGERPRINT:PASSWORD@smp.example.org:5223
     /xftp test xftp://FINGERPRINT:PASSWORD@xftp.example.org:443
     /xftp xftp://FINGERPRINT:PASSWORD@xftp.example.org:443
3. /quit, then start ./backend.sh run and the TUI. The TUI shows a red warning while the
   preset (public) SimpleX servers are still enabled; type  /presets off  there to disable them.
EOF
        exec simplex-chat "${args[@]}"
        ;;
    run)
        [[ $profile == existing ]] && echo "Using your NORMAL profile ($db). Back it up first; see README." >&2
        [[ $profile != existing && ! -e ${db}_chat.db ]] && die "no profile yet: run ./backend.sh init first"
        cat >&2 <<EOF
Local API on 127.0.0.1:$port (unauthenticated: never forward or expose this port).
In another terminal:  cechsmejd-tui --port $port --files $files
Stop with Ctrl+C.
EOF
        exec simplex-chat "${args[@]}" -p "$port"
        ;;
    *) usage ;;
esac
