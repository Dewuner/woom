#!/usr/bin/env bash
# Run from the repository root after cargo build --release.
set -euo pipefail
binary=$PWD/target/release/woom
test -x "$binary"
pointer=$(cargo test --locked --test pointer --no-run --message-format=json |
    jq -r 'select(.target.name=="pointer" and .executable) | .executable')
test -x "$pointer"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

# Never pass the user's display, session bus, or Wayland socket to wtype.
env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" HOME="$tmp" XDG_RUNTIME_DIR="$tmp" \
    USER="$(whoami)" GIO_USE_VFS=local WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=2 WLR_RENDERER=pixman \
    WLR_LIBINPUT_NO_DEVICES=1 dbus-run-session -- bash -euo pipefail -s "$binary" "$pointer" <<'SESSION'
cd "$HOME"
cat > sway.conf <<'CONFIG'
xwayland disable
output HEADLESS-1 mode 1440x900 position 0,0 scale 1.8
output HEADLESS-2 mode 640x480 position 800,0 scale 1
CONFIG
printf '%s\n' '#!/bin/sh' 'test "$*" = cursorpos && echo "$CURSOR"' > hyprctl
chmod +x hyprctl
export PATH="$HOME:$PATH"
timeout 30s sway -c "$HOME/sway.conf" &
compositor=$!
trap 'kill "$compositor" 2>/dev/null || true' EXIT
export WAYLAND_DISPLAY=wayland-1
for i in {1..100}; do
    if [[ -S $HOME/$WAYLAND_DISPLAY ]]; then break; fi
    sleep 0.05
done
[[ -S $HOME/$WAYLAND_DISPLAY ]]
magick -size 600x400 pattern:checkerboard -fill red -draw 'rectangle 146,76 153,83' test.png

snapshot() {
    grim -t ppm -s 1.8 -o HEADLESS-1 "$1-1.ppm"
    grim -t ppm -s 1 -o HEADLESS-2 "$1-2.ppm"
}

# Locate the red marker on the grayscale grid, allowing one pixel of filtering.
check_marker() {
    local box w h x y
    box=$(magick "$1" -channel R,G -separate +channel -compose MinusSrc -composite \
        -threshold 60% -format '%@' info:)
    echo "$1 marker $box"
    IFS=x+ read -r w h x y <<< "$box"
    (( x + w/2 >= $2-1 && x + w/2 <= $2+1 && y + h/2 >= $3-1 && y + h/2 <= $3+1 ))
}

# Compare the red channel of the same pixel before and after compositing.
check_light() {
    local level
    level=$(magick "$1" "$2" -format "%[fx:round(100*u.p{$3,$4}.r/v.p{$3,$4}.r)]\n" info: | sed -n '1p')
    echo "$1 ($3,$4) brightness $level%"
    (( level >= $5 && level <= $6 ))
}

for target in 1 2; do
    other=$((3 - target))
    if [[ $target == 1 ]]; then x=200; y=100; else x=960; y=96; fi
    export CURSOR="$x, $y"
    swaybg -i "$HOME/test.png" -m stretch 2>bg.log &
    bg=$!
    sleep 0.3
    snapshot before
    # Create a keyboard before Woom checks the seat's capabilities.
    # wtype assigns keycodes in first-use order. Reserve Esc=1, 0=11, F=33.
    wtype -d 1 -k Escape 1234567890abcdeghijklmnopqrstuv -s 3200 -k 0 -s 500 -k f \
        -M ctrl -s 1050 -m ctrl -s 1150 -k f -s 900 -k Escape -s 200 &
    keyboard=$!
    sleep 0.3
    WAYLAND_DEBUG=client timeout 8s "$1" 2>client.log &
    client=$!
    sleep 0.5
    kill "$bg"
    sleep 0.2
    snapshot frozen
    kill -0 "$client" || { cat client.log; exit 1; }
    TARGET=$target "$2" --ignored
    # Once the last zoom settles, no callbacks should be requested until new input.
    frames=$(grep -c 'wl_surface@.*\.frame(' client.log)
    sleep 0.1
    [[ $frames -gt 1 && $(grep -c 'wl_surface@.*\.frame(' client.log) == "$frames" ]]
    for i in {1..100}; do
        if grep -Eq 'wl_keyboard@.*\.key, .* 11, 1\)' client.log; then break; fi
        sleep 0.02
    done
    sleep 0.1
    snapshot reset
    for i in {1..60}; do
        if grep -Eq 'wl_keyboard@.*\.key, .* 33, 1\)' client.log; then break; fi
        sleep 0.02
    done
    grep -Eq 'wl_keyboard@.*\.key, .* 33, 1\)' client.log
    LIGHT=1 TARGET=$target "$2" --ignored
    sleep 0.78
    snapshot unlit
    wait "$client" || { cat client.log; exit 1; }
    grep -Eq 'wl_keyboard@.*\.key, .* 1, 1\)' client.log
    wait "$keyboard"
    snapshot after
    cmp "before-$target.ppm" "frozen-$target.ppm"
    cmp "before-$target.ppm" "reset-$target.ppm"
    cmp "before-$target.ppm" out.ppm
    cmp "unlit-$target.ppm" zoom.ppm
    if [[ $target == 1 ]]; then
        cx=360; cy=180; edge=684; expanded=749
    else
        cx=160; cy=96; edge=340; expanded=376
    fi
    check_light spot.ppm "before-$target.ppm" "$cx" "$cy" 99 101
    check_light spot.ppm "before-$target.ppm" "$edge" "$cy" 50 75
    check_light larger.ppm "before-$target.ppm" "$edge" "$cy" 99 101
    check_light moved.ppm "before-$target.ppm" "$cx" "$cy" 23 27
    check_light lit-zoom.ppm zoom.ppm "$expanded" "$cy" 50 75
    if cmp -s zooming.ppm "before-$target.ppm" || cmp -s zooming.ppm zoom.ppm || cmp -s again.ppm out.ppm; then
        echo "Expected zoom to change the image"
        exit 1
    fi
    if [[ $target == 1 ]]; then
        check_marker zooming.ppm 360 180
        check_marker zoom.ppm 360 180
        check_marker drag.ppm 396 198
        check_marker glide.ppm 334 198
    else
        check_marker zooming.ppm 160 96
        check_marker zoom.ppm 160 96
        check_marker drag.ppm 180 106
        check_marker glide.ppm 145 106
    fi
    cmp "frozen-$other.ppm" "after-$other.ppm"
    for n in 1 2; do
        if cmp -s "before-$n.ppm" "after-$n.ppm"; then echo "Static test background on $n"; exit 1; fi
    done
    echo "PASS: frozen HEADLESS-$target, live HEADLESS-$other, animated zoom, drag, glide, reset, spotlight, Esc exit"
done
SESSION
