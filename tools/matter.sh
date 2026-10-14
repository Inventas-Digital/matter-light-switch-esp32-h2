#!/usr/bin/env bash
# chip-tool helpers for commissioning the switch and the light and wiring them
# together with ACL + bindings. Run tools/otbr.sh start (and form) first.
#
#   tools/matter.sh pair-switch            # BLE commissioning of the ESP32-H2 switch
#   tools/matter.sh pair-light <code>      # BLE commissioning of the bulb (QR "MT:..." or 11-digit code)
#   tools/matter.sh light-endpoints        # show the light's endpoints/device types
#   tools/matter.sh acl                    # allow the switch to control/read the light
#   tools/matter.sh bind                   # bind switch endpoint 1 -> light endpoint
#   tools/matter.sh read-light             # read OnOff, CurrentLevel and color temperature
#   tools/matter.sh unpair <node-id>
#
# Environment overrides: SWITCH_NODE (default 1), LIGHT_NODE (2), LIGHT_EP (1),
# SWITCH_PIN (20202021), SWITCH_DISCRIMINATOR (3840).
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SWITCH_NODE="${SWITCH_NODE:-1}"
LIGHT_NODE="${LIGHT_NODE:-2}"
LIGHT_EP="${LIGHT_EP:-1}"
SWITCH_EP=1
SWITCH_PIN="${SWITCH_PIN:-20202021}"
SWITCH_DISCRIMINATOR="${SWITCH_DISCRIMINATOR:-3840}"
CONTROLLER_NODE=112233   # chip-tool's default commissioner node id

# The switch uses Espressif test attestation certificates, and chip-tool does
# not ship the production PAA roots needed to verify the IKEA bulb, so skip
# device attestation during development.
PAIR_OPTS=(--bypass-attestation-verifier true)

dataset() { "$HERE/otbr.sh" dataset; }

case "${1:-}" in
pair-switch)
    chip-tool pairing ble-thread "$SWITCH_NODE" "hex:$(dataset)" "$SWITCH_PIN" "$SWITCH_DISCRIMINATOR" "${PAIR_OPTS[@]}"
    ;;
pair-light)
    [[ -n "${2:-}" ]] || { echo "usage: $0 pair-light <setup code>" >&2; exit 1; }
    chip-tool pairing code-thread "$LIGHT_NODE" "hex:$(dataset)" "$2" "${PAIR_OPTS[@]}"
    ;;
light-endpoints)
    chip-tool descriptor read parts-list "$LIGHT_NODE" 0
    chip-tool descriptor read device-type-list "$LIGHT_NODE" "$LIGHT_EP"
    ;;
acl)
    # Writing the ACL replaces this fabric's entries, so keep the admin entry for chip-tool.
    # Operate (3) on OnOff (6), LevelControl (8) and ColorControl (768) also grants View,
    # which subscriptions need.
    chip-tool accesscontrol write acl "[
        {\"fabricIndex\": 1, \"privilege\": 5, \"authMode\": 2, \"subjects\": [$CONTROLLER_NODE], \"targets\": null},
        {\"fabricIndex\": 1, \"privilege\": 3, \"authMode\": 2, \"subjects\": [$SWITCH_NODE],
         \"targets\": [{\"cluster\": 6, \"endpoint\": $LIGHT_EP, \"deviceType\": null},
                       {\"cluster\": 8, \"endpoint\": $LIGHT_EP, \"deviceType\": null},
                       {\"cluster\": 768, \"endpoint\": $LIGHT_EP, \"deviceType\": null}]}
    ]" "$LIGHT_NODE" 0
    ;;
bind)
    chip-tool binding write binding "[
        {\"fabricIndex\": 1, \"node\": $LIGHT_NODE, \"endpoint\": $LIGHT_EP, \"cluster\": 6},
        {\"fabricIndex\": 1, \"node\": $LIGHT_NODE, \"endpoint\": $LIGHT_EP, \"cluster\": 8},
        {\"fabricIndex\": 1, \"node\": $LIGHT_NODE, \"endpoint\": $LIGHT_EP, \"cluster\": 768}
    ]" "$SWITCH_NODE" "$SWITCH_EP"
    ;;
read-light)
    chip-tool onoff read on-off "$LIGHT_NODE" "$LIGHT_EP"
    chip-tool levelcontrol read current-level "$LIGHT_NODE" "$LIGHT_EP"
    chip-tool colorcontrol read color-temperature-mireds "$LIGHT_NODE" "$LIGHT_EP"
    chip-tool colorcontrol read color-temp-physical-min-mireds "$LIGHT_NODE" "$LIGHT_EP"
    chip-tool colorcontrol read color-temp-physical-max-mireds "$LIGHT_NODE" "$LIGHT_EP"
    ;;
unpair)
    chip-tool pairing unpair "${2:?node id}"
    ;;
*)
    sed -n '2,15p' "$0"
    exit 1
    ;;
esac
