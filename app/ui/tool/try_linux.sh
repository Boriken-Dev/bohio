#!/bin/bash
# Runs the built app against a node of its own on a screen nobody sees (a headless sway), types and draws in it, and keeps
# pictures of what it showed. Fails when a step cannot be seen in the picture, the node's log or the session's window.
#
#   ui/tool/try_linux.sh BUNDLE NODE CANEY FOLDER
#
# BUNDLE is build/linux/ARCH/release/bundle, NODE the example `node` of bohio-app, CANEY a checkout of caney (its
# tool/desktop_test has the virtual pointer and keyboard), FOLDER where the pictures and logs go.
# Needs sway, grim, jq, dbus-run-session, wayland-scanner, cc and xkbcommon's headers.
set -u
[ $# -eq 4 ] || { echo "try_linux.sh BUNDLE NODE CANEY FOLDER" >&2; exit 2; }
if [ -z "${BOHIO_APP_TRY_WORK:-}" ]; then
  BOHIO_APP_TRY_WORK=$(mktemp -d)
  export BOHIO_APP_TRY_WORK
  dbus-run-session --config-file="$3/tool/desktop_test/dbus_session.conf" -- bash "$0" "$@"
  ended=$?
  rm -rf "${BOHIO_APP_TRY_WORK:?}"
  exit $ended
fi
bundle=$1 node=$2 helpers=$3/tool/desktop_test/linux_native folder=$4
work=$BOHIO_APP_TRY_WORK
mkdir -p "$folder" "$work/bin" "$work/home"
mkdir -m 700 "$work/run"
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK WAYLAND_SOCKET
export XDG_RUNTIME_DIR=$work/run BOHIO_APP_HOME=$work/home
# Flutter's OpenGL renderer on Wayland can stop for good as its first window opens: its raster thread waits for a buffer with a
# lock held that the main thread needs to go on. Its software renderer does not.
export FLUTTER_LINUX_RENDERER=${FLUTTER_LINUX_RENDERER:-software}
export GDK_BACKEND=wayland LIBGL_ALWAYS_SOFTWARE=1 GSETTINGS_BACKEND=memory NO_AT_BRIDGE=1 GTK_A11Y=none
pids=()
failed=0
trap 'kill "${pids[@]}" 2>/dev/null; wait 2>/dev/null' EXIT

check() { # check NAME COMMAND...: the command succeeds within 30 seconds
  local name=$1 end=$((SECONDS + 30))
  shift
  until "$@" >/dev/null 2>&1; do
    if [ $SECONDS -ge $end ]; then
      echo "FAIL $name"
      failed=1
      return 1
    fi
    sleep 0.1
  done
  echo "PASS $name"
}

for part in pointer:vp keyboard:vk; do
  xml=$helpers/virtual-${part%:*}.xml
  wayland-scanner client-header "$xml" "$work/bin/${part#*:}.h"
  wayland-scanner private-code "$xml" "$work/bin/${part#*:}.c"
done
cc -O1 -I"$work/bin" -o "$work/bin/input" "$helpers/input.c" "$work/bin/vp.c" "$work/bin/vk.c" \
  -lwayland-client -lxkbcommon || exit 2

cat >"$work/sway.conf" <<'EOF'
output HEADLESS-1 resolution 1280x900
xwayland disable
default_border none
default_floating_border none
for_window [app_id=".*"] floating enable, move position 0 0
EOF
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
  sway -c "$work/sway.conf" >"$folder/sway.log" 2>&1 &
pids+=($!)
check "the screen is there" test -S "$XDG_RUNTIME_DIR/wayland-1" || exit 1
export WAYLAND_DISPLAY=wayland-1
SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock)
export SWAYSOCK

mkfifo "$work/input"
"$work/bin/input" <"$work/input" >"$folder/input.log" 2>&1 &
pids+=($!)
exec 7>"$work/input"
check "the pointer is there" grep -q ready "$folder/input.log" || exit 1

port=7630
"$node" $port "$BOHIO_APP_HOME/client.key" >"$folder/node.log" 2>&1 &
pids+=($!)
check "the node listens" grep -Eq '^listening [^ ]+ sha256:[0-9a-f]{64}$' "$folder/node.log" || exit 1
id=$(sed -n 's/^listening [^ ]* //p' "$folder/node.log")

input() { echo "$*" >&7; sleep 0.05; }
picture() { grim "$folder/$1.png"; }
windows() { swaymsg -t get_tree | jq -e "[recurse(.nodes[]?, .floating_nodes[]?) | select(.app_id != null and $1)] | length == 1"; }
# differs BEFORE NAME: the picture NAME, taken now, shows something, and something else than BEFORE.
differs() { picture "$2" && ! cmp -s "$folder/$1.png" "$folder/$2.png" && { [ "$1" = nothing ] || ! cmp -s "$folder/nothing.png" "$folder/$2.png"; }; }
start() { # start NAME ARGUMENT...
  local name=$1
  shift
  "$bundle/bohio-app" "$@" >"$folder/app-$name.log" 2>&1 &
  app=$!
  pids+=("$app")
  check "$name: a window opens" windows true
  sleep 5
}
stop() {
  kill "$app"
  wait "$app" 2>/dev/null
  sleep 0.5
}
# codes CODE...: evdev key codes, one after the other
codes() { for code in "$@"; do input keys "$code"; done; }

picture nothing
start none
check "the first screen is drawn" differs nothing none
stop

start trust "127.0.0.1:$port"
check "it asks about the machine" differs none trust
stop

start terminal --node "$id" "127.0.0.1:$port"
check "a terminal is drawn" differs none prompt
codes 38 31 57 53 28 # ls /
sleep 1
check "what is typed and answered is drawn" differs prompt terminal
input keys 29 32 # Ctrl+D
sleep 1
check "its end is told" differs terminal ended
stop

start screen --screen --node "$id" "127.0.0.1:$port"
check "a screen is drawn" differs none screen
sleep 2
picture screen
# Right of the panel with the connections, on the screen itself.
input move 500 300 1280 900
input press
for step in $(seq 40); do input move $((500 + step * 10)) $((300 + step % 10 * 12)) 1280 900; done
input release
codes 30 63 # a, F5
check "the pointer arrives" grep -q '^Button .*Press' "$folder/node.log"
check "keys arrive" grep -q '^Key' "$folder/node.log"
sleep 1
check "what changed there is drawn" differs screen drawn
input keys 87 # F11
check "it fills the screen" windows '.fullscreen_mode == 1'
sleep 1
check "the screen is still drawn" differs drawn full
stop
none_failed() { ! grep -l 'xception\|is not a subtype' "$folder"/app-*.log; }
check "nothing failed in the app" none_failed
exit $failed
