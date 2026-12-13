#!/bin/bash
# click.sh NAME X Y [left|right]: click at screen pixel (1280x800) in a test machine.
V=$(cd "$(dirname "$0")" && pwd); name=$1; x=$(( $2 * 32767 / 1280 )); y=$(( $3 * 32767 / 800 )); b=${4:-left}
ev() { "$V/vm.sh" qmp "$name" "{\"execute\":\"input-send-event\",\"arguments\":{\"events\":[$1]}}" >/dev/null; }
ev "{\"type\":\"abs\",\"data\":{\"axis\":\"x\",\"value\":$x}},{\"type\":\"abs\",\"data\":{\"axis\":\"y\",\"value\":$y}}"
sleep 0.3
ev "{\"type\":\"btn\",\"data\":{\"down\":true,\"button\":\"$b\"}}"
sleep 0.1
ev "{\"type\":\"btn\",\"data\":{\"down\":false,\"button\":\"$b\"}}"
