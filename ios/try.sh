#!/bin/bash
# Runs the app in a simulator against ios/core/examples/fakepc.rs.
# Run from the top of the repository, after building both.
set -x
# simctl can hang, and macOS has no timeout command.
t() { local s=$1; shift; perl -e 'alarm shift; exec @ARGV' "$s" "$@"; }
sim() { t 60 xcrun simctl "$@"; }
mkdir -p shots
id=$(xcrun simctl list devices available -j | python3 -c "import json,sys; d=json.load(sys.stdin)['devices']; print([x['udid'] for k in sorted(d) if 'iOS' in k for x in d[k] if 'iPhone' in x['name']][-1])")
sim boot "$id"
t 240 xcrun simctl bootstatus "$id" | tail -1
t 180 xcrun simctl install "$id" ios/simbuild/Build/Products/Debug-iphonesimulator/Orbit.app
for p in all contacts photos photos-add camera; do sim privacy "$id" grant $p ca.orbit.link; done
shot() { sleep "$2"; sim io "$id" screenshot "shots/$1.png"; }
sleep 20 # The home screen comes up after the boot is called done.
go() { SIMCTL_CHILD_ORBIT_OPEN="$1" sim launch --terminate-running-process "$id" ca.orbit.link; }
go ""; shot 1-pair 12
sim io "$id" screenshot --type=jpeg shots/desk.jpg
target/debug/examples/fakepc shots shots/desk.jpg > shots/pc.txt 2>&1 &
pc=$!
sleep 2
go "$(cat shots/url)"; shot 2-home 18
go orbit://remote; shot 3-remote 12
go orbit://files; shot 4-files 10
t 60 xcrun simctl spawn "$id" log show --last 4m --style compact --predicate 'process == "Orbit" AND (messageType >= 16 OR eventMessage CONTAINS "ORBIT")' 2>/dev/null | tail -60 > shots/log.txt
ls "$HOME/Library/Logs/DiagnosticReports" 2>/dev/null | grep -i orbit
kill $pc
