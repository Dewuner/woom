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
timeout 80s sway -c "$HOME/sway.conf" &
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

check_ink() {
    local x=$2 y=$3
    if [[ $target == 1 ]]; then x=$((x*18/10)); y=$((y*18/10)); fi
    local match channel=${4:-r} other=g
    if [[ $channel == b ]]; then other=r; fi
    match=$(magick "$1.ppm" -format "%[fx:p{$x,$y}.$channel-p{$x,$y}.$other > 0.35]" info:)
    [[ $match == 1 ]] || { echo "Missing stroke in $1 at $x,$y"; exit 1; }
}

# Sample the red arm, black outline and clear hotspot with cursor capture enabled.
check_cursor() {
    local x=$3 y=$4 arm=8 edge=1
    if [[ $target == 1 ]]; then x=$((x*18/10)); y=$((y*18/10)); arm=14; edge=2; fi
    local sample
    sample=$(magick "$1.ppm" "$2" -format \
        "%[fx:u.p{$((x+arm)),$((y-1))}.r > 0.8] %[fx:u.p{$((x+arm)),$((y+edge))}.r < 0.4] %[fx:u.p{$x,$y}==v.p{$x,$y}]\n" info: | sed -n '1p')
    [[ $sample == '1 1 1' ]] || { echo "$1 ($x,$y) red/black/clear = $sample"; exit 1; }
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
    # wtype assigns keycodes in first-use order. Reserve Esc=1, 0=11, R=19, A=30, F=33, Z=44.
    wtype -d 1 -k Escape 1234567890bcdeghirjklmnopqstauvfwxy \
        -k F1 -k F2 -k F3 -k F4 -k F5 -k F6 -k F7 -k z -s 3200 -k 0 -s 500 -k f \
        -M ctrl -s 1050 -m ctrl -s 1150 -k f -s 1050 -k 0 \
        -s 900 -P a -s 650 -p a -P r -s 1450 -p r -k 0 -s 500 \
        -M ctrl -k z -s 400 -k z -s 400 -k z -m ctrl -s 850 -k Escape -s 200 &
    keyboard=$!
    sleep 0.3
    WAYLAND_DEBUG=client timeout 15s "$1" 2>client.log &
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
    INK=1 TARGET=$target "$2" --ignored || { grep -E 'wl_keyboard@.*key,|Error' client.log; exit 1; }
    wait "$client" || { cat client.log; exit 1; }
    grep -Eq 'wl_keyboard@.*\.key, .* 1, 1\)' client.log
    wait "$keyboard"
    snapshot after
    cmp "before-$target.ppm" "frozen-$target.ppm"
    cmp "before-$target.ppm" "reset-$target.ppm"
    cmp "before-$target.ppm" out.ppm
    cmp "unlit-$target.ppm" zoom.ppm
    if [[ $target == 1 ]]; then px=200; else px=160; fi
    check_cursor cursor "before-$target.ppm" "$px" "$y"
    check_cursor cursor-spot "before-$target.ppm" "$px" "$y"
    check_cursor cursor-arrow pen.ppm 220 150
    check_ink pen 120 160
    check_ink arrow 288 156
    check_ink rectangle 420 220
    check_ink ink-zoom 60 145
    check_ink ink-pan 80 155
    cmp rectangle.ppm ink-reset.ppm
    cmp arrow.ppm undo1.ppm
    cmp pen.ppm undo2.ppm
    cmp "before-$target.ppm" undo3.ppm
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
    echo "PASS: frozen HEADLESS-$target, live HEADLESS-$other, crosshair, animated zoom, drag, glide, reset, spotlight, annotations, undo, Esc exit"
done

# Use the real Wayland clipboard. Simulate clicking the first notification after the second copy.
cat > notify-send <<'NOTIFY'
#!/bin/sh
case "$*" in
    *critical*) echo "$*" >> errors; exit 0 ;;
esac
echo copied >> copies.log
if [ ! -e first.png ]; then
    wl-paste --type image/png > first.png || exit 1
    while [ ! -e dismissed ]; do sleep 0.03; done
    echo edit
else
    touch dismissed
fi
NOTIFY
printf '%s\n' '#!/bin/sh' 'test "$*" = "-f -" && cat > swappy.png' > swappy
chmod +x notify-send swappy
# Reserve physical Q=16, W=17, E=18, R=19, Y=21, U=22, Enter=28, S=31, D=32, F=33, C=46, Slash=53, Space=57, Tab=15.
keys=(-d 1 -k Escape 1234567890bgj -k Tab qwerkyulmnop -k Return hasdf)
for i in {1..12}; do keys+=(-k "F$i"); done
keys+=(-k c)
for i in {13..18}; do keys+=(-k "F$i"); done
keys+=(-k slash -k F20 -k F21 -k F22)
keys+=(-k space)
# An unfinished selection and a failed copy must both leave Esc available.
printf 'keep' | wl-copy --type text/plain
mkdir fail
printf '%s\n' '#!/bin/sh' 'exit 1' > fail/wl-copy
chmod +x fail/wl-copy
for mode in waiting failure; do
    wtype "${keys[@]}" -s 850 -k q -s 200 -k e -s 200 -k Escape -s 250 &
    keyboard=$!
    sleep 0.35
    if [[ $mode == waiting ]]; then
        WAYLAND_DEBUG=client timeout 4s "$1" --region 2>client.log
        [[ ! -e errors ]]
    else
        PATH="$HOME/fail:$PATH" WAYLAND_DEBUG=client timeout 4s "$1" 2>client.log
        grep -q 'wl-copy failed' client.log
        grep -q critical errors
    fi
    wait "$keyboard"
    grep -Eq 'wl_keyboard@.*\.key, .* 1, 1\)' client.log
    [[ $(wl-paste -n --type text/plain) == keep ]]
    echo "PASS: $mode, Esc and clipboard unchanged"
done
# Test the timed palette and nonmodal help with a real clipboard export.
(
    mkdir controls && cd controls
    export CURSOR='960, 96'
    swaybg -i "$HOME/test.png" -m stretch 2>bg.log &
    bg=$!
    wtype "${keys[@]}" -s 1100 -k 4 -s 1700 -M shift -k slash -m shift -s 600 \
        -k Escape -s 500 -M shift -k slash -m shift -s 400 -k q -s 400 &
    keyboard=$!
    sleep 0.4
    WAYLAND_DEBUG=client timeout 7s "$1" 2>client.log &
    client=$!
    for key in 5 53 1; do
        for attempt in {1..200}; do
            if grep -Eq "wl_keyboard@.*\.key, .* $key, 1\)" client.log; then break; fi
            sleep 0.02
        done
        grep -Eq "wl_keyboard@.*\.key, .* $key, 1\)" client.log
        sleep 0.12
        grim -t ppm -o HEADLESS-2 "key-$key.ppm"
        if [[ $key == 5 ]]; then
            sleep 1.25
            grim -t ppm -o HEADLESS-2 expired.ppm
        fi
    done
    wait "$client"
    wait "$keyboard"
    kill "$bg"
    touch dismissed
    cmp expired.ppm key-1.ppm
    check_light key-53.ppm expired.ppm 600 270 5 42
    [[ $(magick key-5.ppm -format '%[fx:p{340,413}.b-p{340,413}.r>0.35]' info:) == 1 ]]
    wl-paste --type image/png | magick png:- -depth 8 copied.ppm
    cmp "$HOME/before-2.ppm" copied.ppm
    echo "PASS: palette expiry, help, Esc, export without controls"
)
# Middle-click with W must reset width without copying. Export while the HUD is visible.
(
    mkdir width && cd width
    ln -s ../wayland-1 wayland-1
    export CURSOR='960, 96'
    swaybg -i "$HOME/test.png" -m stretch 2>bg.log &
    bg=$!
    wtype "${keys[@]}" -s 1100 -P w -s 1100 -p w -k F1 -s 1350 \
        -P d -s 500 -p d -k e -s 500 -P w -s 400 -k q -s 400 -p w &
    keyboard=$!
    sleep 0.4
    WAYLAND_DEBUG=client timeout 7s "$1" 2>client.log &
    client=$!
    sleep 0.35
    kill "$bg"
    WIDTH=1 TARGET=2 "$2" --ignored
    wait "$client"
    wait "$keyboard"
    touch dismissed
    cmp initial.ppm restored.ppm
    ! cmp -s initial.ppm up.ppm || exit 1
    cmp thick.ppm lingering.ppm
    cmp expired.ppm "$HOME/before-2.ppm"
    [[ $(wc -l < copies.log) == 2 ]]
    wl-paste --type image/png > final.png
    cmp first.png final.png # The HUD must not change any exported pixel.
    magick final.png -depth 8 exported.ppm
    # Compositor and tiny-skia can round translucent outlines one channel level apart.
    [[ $(magick stroke.ppm exported.ppm -compose Difference -composite -format '%[fx:maxima<=1/255]' info:) == 1 ]]
    [[ $(magick exported.ppm -format '%[fx:p{320,243}.r-p{320,243}.g>0.5]' info:) == 1 ]]
    check_light over-ink.ppm expired.ppm 320 225 5 42
    echo "PASS: width scroll, middle reset, expiry, thick stroke and export without HUD"
)
for target in 1 2; do
    mkdir "region-$target"
    cd "region-$target"
    ln -s ../wayland-1 wayland-1
    if [[ $target == 1 ]]; then
        export CURSOR='200, 100'
        geometry=720x468+144+108
        expected=720x468
        cx=342; cy=252; outside=810; cropped=630
        opts=(--region)
        line=d
        copy=(-k e)
        finish=(-k q)
    else
        export CURSOR='960, 96'
        geometry=400x260+80+60
        expected=400x260
        cx=190; cy=140; outside=450; cropped=350
        opts=()
        line=e
        # F1 and F2 signal the virtual pointer to click while Shift is held and after release.
        copy=(-M shift -k F1 -s 350 -m shift)
        finish=(-k F2)
        mkdir -p woom
        printf '%s\n' '[keybindings]' 'line = "E"' > woom/config.toml
    fi
    swaybg -i "$HOME/test.png" -m stretch 2>bg.log &
    bg=$!
    wtype "${keys[@]}" -s 1100 -k s -s 430 -P c -s 400 -p c -k u -s 350 \
        -M ctrl -k r -m ctrl -s 350 -k f -s 300 -k space -s 300 "${copy[@]}" \
        -s 650 -k f -k 4 -k Tab -s 250 -M shift -P c -s 500 -p c -m shift \
        -P "$line" -s 400 -M shift -s 480 -m shift -p "$line" "${finish[@]}" -s 650 &
    keyboard=$!
    sleep 0.4
    XDG_CONFIG_HOME="$PWD" WAYLAND_DEBUG=client timeout 10s "$1" "${opts[@]}" 2>client.log &
    client=$!
    sleep 0.35
    kill "$bg"
    REGION=1 TARGET=$target "$2" --ignored || { grep -E 'wl_keyboard@.*key,|Error' client.log; exit 1; }
    wait "$client" || { tail -20 client.log; exit 1; }
    wait "$keyboard"
    [[ ! -e errors ]] || { cat errors; exit 1; }
    wl-paste --type image/png > final.png
    cmp selected.ppm undone.ppm
    cmp ellipse.ppm redone.ppm
    check_ink ellipse 190 100
    check_ink dot 450 280 b
    check_ink circle 315 210 b
    check_ink free-line 200 260 b
    check_ink snapped-line 200 240 b
    check_light locked.ppm ellipse.ppm "$cx" "$cy" 99 101
    check_light locked.ppm ellipse.ppm "$outside" "$cy" 23 27
    [[ $(wc -l < copies.log) == 2 ]]
    cmp first.png swappy.png
    [[ $(magick identify -format '%wx%h' first.png) == "$expected" ]]
    [[ $(magick identify -format '%wx%h' final.png) == "$expected" ]]
    magick final.png -depth 8 export.ppm
    check_ink export 110 40
    check_ink export 235 150 b
    check_ink export 120 180 b
    magick "$HOME/before-$target.ppm" -crop "$geometry" +repage ref.ppm
    check_light export.ppm ref.ppm 0 0 99 101
    check_light first.png ref.ppm 0 0 99 101
    check_light first.png ref.ppm "$cropped" 0 23 27
    if [[ $target == 1 ]]; then
        echo "PASS: E keeps editing, Q copies and exits"
    else
        echo "PASS: Shift + middle keeps editing, middle copies and exits"
    fi
    echo "PASS: HEADLESS-$target region, $line line snap, undo, redo, spotlight lock, Swappy"
    cd "$HOME"
done

# Only the compositor in this private runtime directory may receive output commands.
sockets=("$HOME"/sway-ipc.*.sock)
[[ ${#sockets[@]} == 1 && -S ${sockets[0]} ]]
export SWAYSOCK=${sockets[0]}
start_woom() {
    : >client.log
    local start=${EPOCHREALTIME/./}
    WAYLAND_DEBUG=client "$1" 2>client.log &
    client=$!
    for i in {1..200}; do
        if grep -Eq 'wl_keyboard@.*\.enter,' client.log; then
            echo "Launch to keyboard focus ($CURSOR): $(( (${EPOCHREALTIME/./} - start) / 1000 )) ms"
            return
        fi
        sleep 0.005
    done
    tail client.log
    exit 1
}

wait_for_exit() {
    for i in {1..100}; do
        if ! kill -0 "$client" 2>/dev/null; then return; fi
        sleep 0.01
    done
    echo "Woom did not exit after $1"
    exit 1
}

wtype -s 15000 -k Escape &
keyboard=$!
sleep 0.2
export CURSOR='960, 96'
snapshot desktop
swaybg -i "$HOME/test.png" -m stretch 2>bg.log &
bg=$!
sleep 0.3
start_woom "$1"
kill "$bg"
sleep 0.2
snapshot held
cmp before-2.ppm held-2.ppm
kill -KILL "$client"
wait "$client" 2>/dev/null || [[ $? == 137 ]]
sleep 0.2
snapshot recovered
cmp desktop-2.ppm recovered-2.ppm

start_woom "$1"
swaymsg -q output HEADLESS-1 disable
sleep 0.2
kill -0 "$client"
swaymsg -q output HEADLESS-1 enable
sleep 0.2
kill -0 "$client"
swaymsg -q output HEADLESS-2 disable
wait_for_exit 'target output removal'
wait "$client"
swaymsg -q output HEADLESS-2 enable
sleep 0.2
start_woom "$1"
kill "$keyboard"
wait_for_exit 'keyboard loss'
if wait "$client"; then echo 'Expected a keyboard disconnect error'; exit 1; fi
grep -q 'keyboard disconnected' client.log
echo "PASS: forced exit, secondary and target output changes, restart, keyboard loss"
SESSION
