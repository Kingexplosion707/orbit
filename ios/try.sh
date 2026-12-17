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
for p in contacts photos camera; do sim privacy "$id" grant $p ca.orbit.link; done
shot() { sleep "$2"; sim io "$id" screenshot "shots/$1.png"; }
sim launch "$id" ca.orbit.link
shot 1-pair 15
sim io "$id" screenshot --type=jpeg shots/desk.jpg
target/debug/examples/fakepc shots shots/desk.jpg > shots/pc.txt 2>&1 &
pc=$!
sleep 2
sim openurl "$id" "$(cat shots/url)"; shot 2-home 20
sim openurl "$id" orbit://remote; shot 3-remote 10
sim terminate "$id" ca.orbit.link
sim launch "$id" ca.orbit.link; sleep 8
sim openurl "$id" orbit://files; shot 4-files 8
t 60 xcrun simctl spawn "$id" log show --last 4m --style compact --predicate 'process == "Orbit" AND messageType >= 16' 2>/dev/null | tail -60 > shots/log.txt
ls "$HOME/Library/Logs/DiagnosticReports" 2>/dev/null | grep -i orbit
kill $pc
