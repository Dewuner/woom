#!/usr/bin/env bash
# Default to a recorder double. --gpu uses real wl-screenrec on synthetic outputs.
set -euo pipefail
binary=$PWD/target/release/woom
pointer=$(cargo test --locked --test pointer --no-run --message-format=json |
    jq -r 'select(.target.name=="pointer" and .executable) | .executable')
[[ -x $binary && -x $pointer ]]
renderer=pixman
if [[ ${1:-} == --gpu ]]; then renderer=gles2; fi
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
env -i PATH="$PATH" LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-}" HOME="$tmp" XDG_RUNTIME_DIR="$tmp" \
    USER="$(whoami)" GIO_USE_VFS=local WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=2 \
    WLR_RENDERER="$renderer" WLR_LIBINPUT_NO_DEVICES=1 dbus-run-session -- \
    bash -euo pipefail -s "$binary" "$pointer" <<'SESSION'
cd "$HOME"
cat > sway.conf <<'CONFIG'
xwayland disable
output HEADLESS-1 mode 1440x900 position 0,0 scale 1.8
output HEADLESS-2 mode 640x480 position 800,0 scale 1
CONFIG
printf '%s\n' '#!/bin/sh' 'test "$*" = cursorpos && echo "$CURSOR"' > hyprctl
printf '%s\n' '#!/bin/sh' 'echo "$*" >> notices' > notify-send
chmod +x notify-send hyprctl
export PATH="$HOME:$PATH" WAYLAND_DISPLAY=wayland-1
timeout 45s sway -c "$HOME/sway.conf" &
compositor=$!
trap 'kill "$compositor" 2>/dev/null || true' EXIT
for i in {1..100}; do
    if [[ -S $HOME/$WAYLAND_DISPLAY ]]; then break; fi
    sleep 0.05
done
[[ -S $HOME/$WAYLAND_DISPLAY ]]
export CURSOR='960, 96'
wtype -s 600 -k Escape -s 200 &
keyboard=$!
sleep 0.15
timeout 3s "$1" --record
wait "$keyboard"
[[ ! -e notices && ! -e Videos ]]
[[ $("$1" --status | jq -r .state) == idle ]]
echo "PASS: Esc cancels silently"

if [[ $WLR_RENDERER == pixman ]]; then
    cat > wl-screenrec <<'MOCK'
#!/bin/bash
set -eu
echo "$*" >> calls
[[ $* != *--no-damage* && $* != *--capture-backend* ]] || { echo "expected automatic backend selection" >&2; exit 1; }
[[ ${@: -2:1} == -f && ${!#} == "$HOME"/Videos/woom/*.mp4 ]] || exit 2
if [[ -e fail ]]; then exit 7; fi
if [[ -e crash ]]; then
    trap 'echo partial > "${!#}"; touch child-stopped; exit 0' INT
    touch ready
    while :; do sleep 0.03; done
fi
trap 'touch saving; sleep 0.4; test ! -e notices; echo finished > "${!#}"; exit 0' INT
grim -o "HEADLESS-$TARGET" -s 1 first.png
echo header > "${!#}"
touch ready
while :; do sleep 0.03; done
MOCK
    chmod +x wl-screenrec
fi

wtype -s 23000 -k Escape &
keyboard=$!
sleep 0.2
for mode in 1 2 crash fail; do
    case $mode in
        1|2) export TARGET=$mode ;;
        *) [[ $WLR_RENDERER == pixman ]] || break; touch "$mode" ;;
    esac
    if [[ $TARGET == 1 ]]; then
        export CURSOR='200, 100'
        geometry='80,60 400x260'
        dimensions=720x468
    else
        export CURSOR='960, 96'
        geometry='880,60 401x261'
        dimensions=401x261
    fi
    swaybg -c '#ff0000' &
    bg=$!
    sleep 0.2
    WAYLAND_DEBUG=client env --default-signal=INT "$1" --record 2>client.log &
    owner=$!
    for i in {1..100}; do
        if grep -q 'wl_keyboard@.*\.enter,' client.log; then break; fi
        sleep 0.02
    done
    grep -q 'wl_keyboard@.*\.enter,' client.log || { tail client.log; exit 1; }
    [[ $("$1" --status | jq -r .state) == selecting ]]
    timeout 2s "$1" --record
    kill "$bg"
    swaybg -c '#0000ff' &
    bg=$!
    sleep 0.2
    RECORD=1 "$2" --ignored
    if [[ $mode == fail ]]; then
        if wait "$owner"; then exit 1; fi
        grep '录屏失败' notices
        [[ -z $(find Videos -type f -empty) ]]
        echo "PASS: failed recorder, empty file removed"
        break
    fi
    if [[ $WLR_RENDERER == pixman ]]; then
        for i in {1..100}; do [[ -e ready ]] && break; sleep 0.02; done
        [[ -e ready ]] || { tail client.log; exit 1; }
        if [[ $mode == crash ]]; then
            kill -KILL "$owner"
            wait "$owner" 2>/dev/null || [[ $? == 137 ]]
            for i in {1..100}; do [[ -e child-stopped ]] && break; sleep 0.02; done
            [[ -e child-stopped && ! -e notices ]]
            kill "$bg"
            echo "PASS: recorder interrupted on owner death"
            continue
        fi
        grep -F -- "--geometry=$geometry --max-fps 60 " calls
        [[ $(wc -l < calls) == "$TARGET" ]]
        rm ready
    fi
    for i in {1..50}; do
        if [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
        sleep 0.04
    done
    "$1" --status | jq -e '.state == "recording" and .elapsed >= 0' || { tail -30 client.log; exit 1; }
    sleep 0.1
    grim -o "HEADLESS-$TARGET" -s 1 hud.png
    # Clock center is x=280 and the red dot is 37px to the left. The top left
    # corner is outside the selection (80,60), even on a fractional scale.
    magick hud.png -format 'dot=%[pixel:p{243,33}] corner=%[pixel:p{75,55}]\n' info:
    [[ $(magick hud.png -format '%[fx:p{243,33}.r>0.7 && p{75,55}.r>0.45 && p{81,61}.b>0.9]' info:) == 1 ]] || { grep -E 'HUD|Error|error' client.log; exit 1; }
    if [[ $WLR_RENDERER == pixman ]]; then
        timeout 3s "$1" &
        demo=$!
        sleep 0.3
        grim -o "HEADLESS-$TARGET" -s 1 frozen.png
        [[ $(magick frozen.png -format '%[fx:p{243,33}.b>0.9 && p{75,55}.b>0.9]' info:) == 1 ]]
        wtype -k Escape -s 100
        wait "$demo"
        sleep 0.9
        "$1" --status | jq -e '.elapsed >= 1'
        grim -o "HEADLESS-$TARGET" -s 1 restored.png
        [[ $(magick restored.png -format '%[fx:p{243,33}.r>0.7]' info:) == 1 ]]
        if cmp -s hud.png restored.png; then echo "HUD timer did not advance"; exit 1; fi
    else
        sleep 0.7
        kill -0 "$owner" || { tail -30 client.log; exit 1; }
        # Change the live screen so the video must contain more than one frame.
        old_bg=$bg
        swaybg -c '#00ff00' &
        bg=$!
        sleep 0.2
        kill "$old_bg"
        sleep 0.2
        timeout 3s "$1" --region &
        demo=$!
        sleep 0.3
        wtype -k Escape -s 100
        wait "$demo"
        # Sway's ext capture sends frames only on damage. Mark the end of the
        # live desktop interval with a second green frame for the MP4 timeline.
        sleep 0.45
        old_bg=$bg
        swaybg -c '#00f010' &
        bg=$!
        sleep 0.15
        kill "$old_bg"
        sleep 0.15
    fi
    [[ ! -e notices ]]
    if [[ $TARGET == 2 ]]; then
        kill -INT "$owner"
    else
        CURSOR=invalid timeout 2s "$1" --record-full
    fi
    if [[ $WLR_RENDERER == pixman ]]; then
        for i in {1..100}; do [[ -e saving ]] && break; sleep 0.02; done
        [[ $("$1" --status | jq -r .state) == saving ]]
        rm saving
    fi
    wait "$owner" || { tail -30 client.log; exit 1; }
    [[ $("$1" --status | jq -r .state) == idle ]]
    [[ $(wc -l < notices) == 1 ]]
    file=$(sed -n 's/^.*录屏已保存到 //p' notices)
    [[ $file == "$HOME"/Videos/woom/*.mp4 && -s $file ]]
    [[ $(find Videos/woom -name '*.mp4' | wc -l) == "$TARGET" ]]
    if [[ $WLR_RENDERER == pixman ]]; then
        grep -qx finished "$file"
    else
        actual=$(ffprobe -v error -show_entries stream=width,height -of csv=p=0:s=x "$file")
        [[ $actual == "$dimensions" ]] || { echo "Expected $dimensions, got $actual"; exit 1; }
        duration=$(ffprobe -v error -show_entries stream=duration -of csv=p=0 "$file")
        echo "$actual, $duration seconds"
        awk -v t="$duration" 'BEGIN {exit !(t > 1.75)}'
        # The synthetic desktop has no red content. Check the entire encoded crop,
        # including the outermost rows and columns, for leaked dots, text or corners.
        red=$(ffmpeg -v error -i "$file" -vf format=rgb24,extractplanes=r -fps_mode passthrough -enc_time_base demux -pix_fmt gray -f rawvideo - |
            LC_ALL=C tr -d '\000-\230' | wc -c)
        [[ $red == 0 ]] || { echo "Found $red unexpected red pixels"; exit 1; }
        # Inspect the same patch throughout: live blue, green under Woom's shade, live green.
        ffmpeg -v error -i "$file" -vf crop=32:32:0:0,settb=1/60,setpts=N -enc_time_base filter -fps_mode passthrough "frame-$TARGET-%04d.png"
        frames=(frame-"$TARGET"-*.png)
        cp "${frames[0]}" first.png
        magick identify -format '%[fx:p{20,20}.g>0.4 && p{20,20}.g<0.7]\n' "${frames[@]}" > shade
        grep -qx 1 shade
        [[ $(magick "${frames[-1]}" -format '%[fx:p{20,20}.g>0.9]' info:) == 1 ]]
    fi
    [[ $(magick first.png -format '%[fx:p{20,20}.b>0.9]' info:) == 1 ]]
    rm notices
    kill "$bg"
    echo "PASS: HEADLESS-$TARGET live frame, region, single recorder, notification after save"
done
kill "$keyboard"
if [[ $WLR_RENDERER == pixman ]]; then
    kill "$bg"
    rm fail crash notices
fi

for TARGET in 1 2; do
    if [[ $TARGET == 1 ]]; then
        export CURSOR='799, 100'
        dimensions=1440x900
        stop=--record
    else
        export CURSOR='800, 100'
        dimensions=640x480
        stop=--record-full
    fi
    swaybg -c '#0000ff' &
    bg=$!
    sleep 0.2
    WAYLAND_DEBUG=client env --default-signal=INT "$1" --record-full 2>client.log &
    owner=$!
    for i in {1..80}; do
        if [[ -S woom-record-$WAYLAND_DISPLAY.sock ]] &&
            [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
        sleep 0.05
    done
    "$1" --status | jq -e '.state == "recording"' || { tail -30 client.log; exit 1; }
    if grep -E 'get_layer_surface|get_keyboard|\.capture\(' client.log; then exit 1; fi
    [[ ! -e notices ]]
    kill "$bg"
    swaybg -c '#00ff00' &
    bg=$!
    sleep 0.4
    CURSOR=invalid timeout 2s "$1" "$stop"
    wait "$owner" || { tail -30 client.log; exit 1; }
    [[ $("$1" --status | jq -r .state) == idle && $(wc -l < notices) == 1 ]]
    file=$(sed -n 's/^.*录屏已保存到 //p' notices)
    [[ $file == "$HOME"/Videos/woom/*.mp4 && -s $file ]]
    if [[ $WLR_RENDERER == pixman ]]; then
        grep -F -- "--output=HEADLESS-$TARGET --max-fps 60 " calls
        grep -qx finished "$file"
    else
        actual=$(ffprobe -v error -show_entries stream=width,height -of csv=p=0:s=x "$file")
        [[ $actual == "$dimensions" ]] || { echo "Expected $dimensions, got $actual"; exit 1; }
    fi
    rm notices
    kill "$bg"
    echo "PASS: HEADLESS-$TARGET full $dimensions, no overlay, stopped via $stop"
done
SESSION
