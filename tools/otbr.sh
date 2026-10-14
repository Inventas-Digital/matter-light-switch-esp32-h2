#!/usr/bin/env bash
# Development OpenThread Border Router on this PC, using the nRF52840 dongle
# (flashed with ot-rcp) as the radio. Uses the user-space build in
# ~/esp/ot-br-posix/build; nothing is installed system-wide.
#
#   tools/otbr.sh start      # run otbr-agent in the foreground (needs sudo)
#   tools/otbr.sh form       # form a new Thread network (first time only)
#   tools/otbr.sh dataset    # print the active dataset as hex (for chip-tool)
#   tools/otbr.sh state      # print Thread role
#   tools/otbr.sh srp-hosts  # list devices registered with the SRP server
#   tools/otbr.sh srp-clear  # drop stale SRP registrations (after factory resets)
#   tools/otbr.sh ctl ...    # run any ot-ctl command
set -euo pipefail

OTBR_DIR="${OTBR_DIR:-$HOME/esp/ot-br-posix/build}"
AGENT="$OTBR_DIR/src/agent/otbr-agent"
OT_CTL="$OTBR_DIR/third_party/openthread/repo/src/posix/ot-ctl"
RCP="${RCP:-$(ls /dev/serial/by-id/*OpenThread_Device* 2>/dev/null | head -n1)}"
INFRA_IF="${INFRA_IF:-$(ip route show default | awk '/default/ {print $5; exit}')}"
THREAD_IF="${THREAD_IF:-wpan0}"

ctl() { sudo "$OT_CTL" -I "$THREAD_IF" "$@"; }

case "${1:-}" in
start)
    [[ -n "$RCP" ]] || { echo "nRF52840 RCP dongle not found" >&2; exit 1; }
    echo "RCP: $RCP  infra: $INFRA_IF  thread: $THREAD_IF"
    # Same kernel settings as ot-br-posix's setup scripts: forward between the
    # Thread and infrastructure links and accept route information from RAs.
    sudo mkdir -p /var/lib/thread
    sudo sysctl -q -w net.ipv6.conf.all.forwarding=1
    sudo sysctl -q -w "net.ipv6.conf.$INFRA_IF.accept_ra=2"
    sudo sysctl -q -w "net.ipv6.conf.$INFRA_IF.accept_ra_rt_info_max_plen=64"
    exec sudo "$AGENT" -d 6 -v -I "$THREAD_IF" -B "$INFRA_IF" \
        "spinel+hdlc+uart://$RCP?uart-baudrate=1000000"
    ;;
form)
    ctl dataset init new
    ctl dataset networkname "${NETWORK_NAME:-MatterDev}"
    ctl dataset commit active
    ctl ifconfig up
    ctl thread start
    echo "Waiting for leader role..."
    for _ in $(seq 20); do
        state=$(ctl state | head -n1)
        [[ "$state" == leader ]] && break
        sleep 1
    done
    ctl state
    ctl dataset active -x
    ;;
dataset)
    # The REST API (port 8081) needs no sudo; fall back to ot-ctl.
    curl -sf -H "Accept: text/plain" http://localhost:8081/node/dataset/active ||
        ctl dataset active -x | head -n1
    echo
    ;;
state)
    ctl state
    ;;
srp-hosts)
    ctl srp server host
    ;;
srp-clear)
    # Drop all SRP registrations, e.g. a stale one left by a device that was
    # factory reset without unregistering. Live devices register again on retry.
    ctl srp server disable
    sleep 1
    ctl srp server enable
    ;;
ctl)
    shift
    ctl "$@"
    ;;
*)
    sed -n '2,14p' "$0"
    exit 1
    ;;
esac
