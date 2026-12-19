#!/usr/bin/env bash
# Runs the Android APK on an emulator and takes phone screenshots of every main screen,
# plus a short screen recording. Used by the "phone-test" job in .github/workflows/build.yml.
# Screens other than the first start use the app's made-up demo data.
set -u
APK="$1"
OUT="${2:-phone-shots}"
PKG=app.remoterust
ACT="$PKG/android.app.NativeActivity"
EXT="/sdcard/Android/data/$PKG/files"
mkdir -p "$OUT"

adb wait-for-device
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
adb install -r "$APK"
adb shell wm size
adb shell wm density

shot() { adb exec-out screencap -p > "$OUT/$1.png"; echo "shot $1 ($(stat -c %s "$OUT/$1.png") bytes)"; }
start() {
  adb shell am force-stop "$PKG"
  sleep 1
  adb shell am start -W -n "$ACT" >/dev/null
  sleep "${1:-7}"
}
demo() {
  adb shell mkdir -p "$EXT"
  adb shell "echo $1 > $EXT/demo-view"
  start "${2:-7}"
}

# 1. The real first start: setting up the vault.
start 10
shot 01-first-start
adb logcat -d | grep -iE "remoterust|RustStdout|panic|FATAL" | tail -40 > "$OUT/logcat-first-start.txt" || true

# 2. Every main screen with demo data.
n=2
for v in welcome home more settings editor new-device connect-id-phone terminal about tailscale keys; do
  demo "$v"
  shot "$(printf '%02d' $n)-$v"
  n=$((n + 1))
done

# 3. The terminal with the on-screen keyboard: tap the terminal, type a word.
demo terminal
read -r W H < <(adb shell wm size | grep -oE '[0-9]+x[0-9]+' | tail -1 | tr 'x' ' ')
adb shell input tap $((W / 2)) $((H / 3))
sleep 3
adb shell input text "uptime"
sleep 2
shot "$(printf '%02d' $n)-terminal-keyboard"
n=$((n + 1))

# 4. The device list: scroll with a finger, and a short recording of it.
demo home
adb shell screenrecord --time-limit 12 /sdcard/rr-phone.mp4 &
REC=$!
sleep 1
adb shell input swipe $((W / 2)) $((H * 3 / 4)) $((W / 2)) $((H / 4)) 400
sleep 2
adb shell input swipe $((W / 2)) $((H / 4)) $((W / 2)) $((H * 3 / 4)) 400
sleep 2
adb shell input tap $((W / 2)) $((H * 2 / 5))
sleep 4
wait $REC || true
adb pull /sdcard/rr-phone.mp4 "$OUT/phone-recording.mp4" || true
shot "$(printf '%02d' $n)-after-tap"

adb shell rm -f "$EXT/demo-view"
adb logcat -d | grep -iE "remoterust|RustStdout|panic|FATAL" | tail -80 > "$OUT/logcat.txt" || true
ls -la "$OUT"
