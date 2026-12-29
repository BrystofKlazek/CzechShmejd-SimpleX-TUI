#!/usr/bin/env bash
# Local test network for development. Nothing here touches real servers or real profiles:
# official SMP + XFTP server images run in Docker, published on 127.0.0.1 only, and two
# throwaway SimpleX profiles (alice, bob) use only those servers.
#
#   dev/lab.sh up        start servers + backends (alice on :5301, bob on :5302)
#   dev/lab.sh connect   make alice and bob contacts (needs websocat + jq)
#   dev/lab.sh down      stop backends and servers (data is kept)
#   dev/lab.sh clean     down + delete all lab data and Docker volumes
#
# Then e.g.:  cargo run -- --no-start --port 5301 --files "${LAB:-${XDG_CACHE_HOME:-$HOME/.cache}/cechsmejd-lab}/alice/files"
set -euo pipefail
umask 077
LAB=${LAB:-"${XDG_CACHE_HOME:-$HOME/.cache}/cechsmejd-lab"}
SMP_PORT=15223 XFTP_PORT=18443
mkdir -p "$LAB"

servers_up() {
    [[ -f $LAB/smp.pass ]] || head -c 12 /dev/urandom | base64 | tr -d '/+=' > "$LAB/smp.pass"
    [[ -f $LAB/xftp.pass ]] || head -c 12 /dev/urandom | base64 | tr -d '/+=' > "$LAB/xftp.pass"
    docker start cstui-lab-smp >/dev/null 2>&1 || docker run -d --name cstui-lab-smp \
        -e ADDR=127.0.0.1 -e PASS="$(cat "$LAB/smp.pass")" -e WEB_MANUAL=1 \
        -v cstui-lab-smp-etc:/etc/opt/simplex -v cstui-lab-smp-var:/var/opt/simplex \
        -p 127.0.0.1:$SMP_PORT:5223 simplexchat/smp-server:latest >/dev/null
    # /srv/xftp is the file store; the image expects it to be a mounted volume.
    docker start cstui-lab-xftp >/dev/null 2>&1 || docker run -d --name cstui-lab-xftp \
        -e ADDR=127.0.0.1 -e PASS="$(cat "$LAB/xftp.pass")" -e QUOTA=1gb \
        -v cstui-lab-xftp-etc:/etc/opt/simplex-xftp -v cstui-lab-xftp-var:/var/opt/simplex-xftp \
        -v cstui-lab-xftp-files:/srv/xftp \
        -p 127.0.0.1:$XFTP_PORT:443 simplexchat/xftp-server:latest >/dev/null
    for _ in $(seq 30); do
        docker exec cstui-lab-smp test -f /etc/opt/simplex/fingerprint 2>/dev/null &&
            docker exec cstui-lab-xftp test -f /etc/opt/simplex-xftp/fingerprint 2>/dev/null && break
        sleep 1
    done
    SMP="smp://$(docker exec cstui-lab-smp cat /etc/opt/simplex/fingerprint):$(cat "$LAB/smp.pass")@127.0.0.1:$SMP_PORT"
    XFTP="xftp://$(docker exec cstui-lab-xftp cat /etc/opt/simplex-xftp/fingerprint):$(cat "$LAB/xftp.pass")@127.0.0.1:$XFTP_PORT"
}

backend_up() { # name port
    local d="$LAB/$1"
    mkdir -p "$d/profile" "$d/files" "$d/tmp"
    if [[ -f $d/pid ]] && kill -0 "$(cat "$d/pid")" 2>/dev/null; then
        echo "$1 already running"; return
    fi
    # -s/--xftp-server: this session uses only the lab servers, never presets.
    setsid simplex-chat -d "$d/profile/simplex" --temp-folder "$d/tmp" --files-folder "$d/files" \
        -s "$SMP" --xftp-server "$XFTP" --user-display-name "$1" -p "$2" \
        > "$d/backend.log" 2>&1 < /dev/null &
    echo $! > "$d/pid"
    for _ in $(seq 20); do ss -ltn | grep -q "127.0.0.1:$2 " && break; sleep 0.5; done
    echo "$1: port $2, files $d/files"
}

backend_down() {
    local f="$LAB/$1/pid"
    [[ -f $f ]] && kill "$(cat "$f")" 2>/dev/null || true
    rm -f "$f"
}

ws() { # port command → prints the response to that command
    jq -cn --arg c "$2" '{corrId:"1",cmd:$c}' | { cat; sleep 3; } |
        timeout 10 websocat --text "ws://127.0.0.1:$1" | jq -c 'select(.corrId=="1")'
}

case "${1:-}" in
    up) servers_up; backend_up alice 5301; backend_up bob 5302 ;;
    connect)
        link=$(ws 5301 "/_connect 1" | jq -r '.resp.connLinkInvitation.connFullLink')
        [[ $link == simplex:* ]] || { echo "could not create invitation" >&2; exit 1; }
        ws 5302 "/connect $link" | jq -r '.resp.type'
        echo "Wait a few seconds for 'contactConnected', then refresh the TUI (F5)."
        ;;
    down)
        backend_down alice; backend_down bob
        docker stop cstui-lab-smp cstui-lab-xftp >/dev/null 2>&1 || true
        ;;
    clean)
        "$0" down
        docker rm cstui-lab-smp cstui-lab-xftp >/dev/null 2>&1 || true
        docker volume rm cstui-lab-smp-etc cstui-lab-smp-var cstui-lab-xftp-etc \
            cstui-lab-xftp-var cstui-lab-xftp-files >/dev/null 2>&1 || true
        rm -rf "$LAB"
        ;;
    *) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
