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
    XDG_CONFIG_HOME="$tmp/config" USER="$(whoami)" GIO_USE_VFS=local \
    WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=2 \
    WLR_RENDERER="$renderer" WLR_LIBINPUT_NO_DEVICES=1 dbus-run-session -- \
    bash -euo pipefail -s "$binary" "$pointer" <<'SESSION'
cd "$HOME"

wait_for_file() {
    for i in {1..100}; do
        [[ -s $1 ]] && return 0
        sleep 0.02
    done
    echo "Timed out waiting for $1" >&2
    return 1
}

assert_absent() {
    if grep -qF -- "$1" "$2"; then
        echo "Unexpected '$1' in $2" >&2
        return 1
    else
        [[ $? == 1 ]]
    fi
}

cat > sway.conf <<'CONFIG'
xwayland disable
output HEADLESS-1 mode 1440x900 position 0,0 scale 1.8
output HEADLESS-2 mode 640x480 position 800,0 scale 1
CONFIG
printf '%s\n' '#!/bin/sh' 'test "$*" = cursorpos && echo "$CURSOR"' > hyprctl
printf '%s\n' '#!/bin/sh' 'echo "$*" >> notices' > notify-send
chmod +x notify-send hyprctl
export PATH="$HOME:$PATH" WAYLAND_DISPLAY=wayland-1
timeout 90s sway -c "$HOME/sway.conf" &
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
printf '%s\n' "$*" >> calls
[[ $* != *--no-damage* && $* != *--capture-backend* ]] || { echo "expected automatic backend selection" >&2; exit 1; }
[[ ${@: -2:1} == -f && ${!#} == *.mp4 ]] || exit 2
if [[ -e fail ]]; then
    printf 'warning: falling back to normal mode\nerror: cannot open encoder\n0 fps\n' >&2
    exit 7
fi
if [[ -e crash ]]; then
    trap 'echo partial > "${!#}"; touch child-stopped; exit 0' INT
    touch ready
    while :; do sleep 0.03; done
fi
trap 'touch saving; sleep 0.4; if [[ ! -e allow-notices ]]; then test ! -e notices; fi; echo finished > "${!#}"; exit 0' INT
grim -o "HEADLESS-$TARGET" -s 1 first.png
echo header > "${!#}"
touch ready
while :; do sleep 0.03; done
MOCK
    chmod +x wl-screenrec
fi

wtype -s 60000 -k Escape &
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
            rm ready
            kill "$bg"
            echo "PASS: recorder interrupted on owner death"
            continue
        fi
        grep -F -- "--geometry=$geometry --max-fps 60 --bitrate 5000000B -f $HOME/Videos/woom/" calls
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
    wait_for_file notices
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
    wait_for_file notices
    [[ $("$1" --status | jq -r .state) == idle && $(wc -l < notices) == 1 ]]
    file=$(sed -n 's/^.*录屏已保存到 //p' notices)
    [[ $file == "$HOME"/Videos/woom/*.mp4 && -s $file ]]
    if [[ $WLR_RENDERER == pixman ]]; then
        rm ready
        grep -F -- "--output=HEADLESS-$TARGET --max-fps 60 --bitrate 5000000B -f $HOME/Videos/woom/" calls
        grep -qx finished "$file"
    else
        actual=$(ffprobe -v error -show_entries stream=width,height -of csv=p=0:s=x "$file")
        [[ $actual == "$dimensions" ]] || { echo "Expected $dimensions, got $actual"; exit 1; }
    fi
    rm notices
    kill "$bg"
    echo "PASS: HEADLESS-$TARGET full $dimensions, no overlay, stopped via $stop"
done

mkdir -p "$XDG_CONFIG_HOME/woom"
cfg="$XDG_CONFIG_HOME/woom/config.toml"

if [[ $WLR_RENDERER == pixman ]]; then
    # 1. Config isolation, spaces in path, custom template, snapshot under mid-recording corruption.
    cat > "$cfg" <<'TOML'
[keybindings]
line = "A"

[recording]
directory = "~//my clips/sub dir"
filename = "Woom-{mode}-{date}_{time}"
max_fps = 30
codec = "h264"
bitrate_mbps = 20
capture_cursor = false
notify_on_save = false
TOML
    export TARGET=2
    export CURSOR='960, 96'
    wtype -s 400 -k Escape -s 100 &
    esc_k=$!
    sleep 0.1
    timeout 3s "$1" --record
    wait "$esc_k"
    [[ ! -e "$HOME/my clips" && ! -e notices ]]
    echo "PASS: Esc cancel with custom directory does not create directory"

    rm -f calls
    swaybg -c '#0000ff' &
    bg=$!
    sleep 0.2
    WAYLAND_DEBUG=client env --default-signal=INT "$1" --record 2>client.log &
    owner=$!
    for i in {1..100}; do
        if grep -q 'wl_keyboard@.*\.enter,' client.log; then break; fi
        sleep 0.02
    done
    grep -q 'wl_keyboard@.*\.enter,' client.log || { tail client.log; exit 1; }
    RECORD=1 "$2" --ignored
    for i in {1..100}; do [[ -e ready ]] && break; sleep 0.02; done
    [[ -e ready ]] || { tail client.log; exit 1; }
    rm ready
    for i in {1..50}; do
        if [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
        sleep 0.04
    done
    # Corrupt config while recording; active recording and stop must still use startup snapshot.
    printf '[recording]\nmax_fps = 999\n' > "$cfg"
    "$1" --status | jq -e '.state == "recording"'
    timeout 2s "$1" --record-full
    wait "$owner" || { tail -30 client.log; exit 1; }
    [[ ! -e notices ]]
    grep -F -- "--geometry=880,60 401x261 --max-fps 30 --bitrate 2500000B --codec avc --no-cursor -f $HOME/my clips/sub dir/Woom-region-" calls
    saved=("$HOME/my clips/sub dir"/Woom-region-*.mp4)
    [[ ${#saved[@]} == 1 && -s ${saved[0]} ]]
    grep -qx finished "${saved[0]}"
    # Next recording must fail against the corrupted config and send a plain-text error notice.
    if "$1" --record-full 2>bad.err; then exit 1; fi
    grep -q 'recording.max_fps' bad.err
    grep -q '录屏失败：' notices
    grep -qF -- '--check-config' notices
    assert_absent $'\x1b' notices
    rm notices bad.err
    # Freeze mode must stay unaffected by a bad [recording] section when TOML syntax is valid.
    cat > "$cfg" <<'TOML'
[keybindings]
line = "T"
[recording]
max_fps = 999
TOML
    timeout 3s "$1" 2>freeze.err &
    demo=$!
    sleep 0.3
    wtype -k Escape -s 100
    wait "$demo"
    assert_absent 'Using default shortcuts' freeze.err
    rm freeze.err
    kill "$bg"
    echo "PASS: config snapshot, mid-recording corruption, section isolation, quiet save"

    # 2. Mid-recording config deletion, fixed filename collision, codecs, unwritable directory, failure notice when notify_on_save=false.
    cat > "$cfg" <<'TOML'
[recording]
directory = "~/fixed out"
filename = "demo"
codec = "hevc"
bitrate_mbps = 10
notify_on_save = true
TOML
    rm -f calls
    swaybg -c '#0000ff' &
    bg=$!
    sleep 0.2
    export CURSOR='800, 100'
    "$1" --record-full 2>client.log &
    owner=$!
    for i in {1..100}; do [[ -e ready ]] && break; sleep 0.02; done
    rm ready
    for i in {1..50}; do
        if [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
        sleep 0.04
    done
    rm "$cfg"
    "$1" --status | jq -e '.state == "recording"'
    timeout 2s "$1" --record
    wait "$owner"
    grep -F -- "--output=HEADLESS-2 --max-fps 60 --bitrate 1250000B --codec hevc -f $HOME/fixed out/demo.mp4" calls
    wait_for_file notices
    grep -q "录屏已保存到 $HOME/fixed out/demo.mp4" notices
    rm notices

    # Second run with same static filename must append -1 without overwriting.
    cat > "$cfg" <<'TOML'
[recording]
directory = "~/fixed out"
filename = "demo"
codec = "av1"
notify_on_save = false
TOML
    rm -f calls
    "$1" --record-full 2>client.log &
    owner=$!
    for i in {1..100}; do [[ -e ready ]] && break; sleep 0.02; done
    rm ready
    for i in {1..50}; do
        if [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
        sleep 0.04
    done
    timeout 2s "$1" --record-full
    wait "$owner"
    [[ ! -e notices && -s "$HOME/fixed out/demo.mp4" && -s "$HOME/fixed out/demo-1.mp4" ]]
    grep -F -- "--codec av1 -f $HOME/fixed out/demo-1.mp4" calls

    # Failure still notifies even when notify_on_save = false.
    touch fail
    if "$1" --record-full 2>/dev/null; then exit 1; fi
    grep -q '录屏失败：' notices
    grep -qF 'cannot open encoder' notices
    assert_absent 'falling back' notices
    assert_absent '--check-config' notices
    rm fail notices

    # Unwritable directory (blocked by regular file) fails and notifies.
    touch "$HOME/not-a-dir"
    cat > "$cfg" <<TOML
[recording]
directory = "$HOME/not-a-dir"
notify_on_save = false
TOML
    if "$1" --record-full 2>/dev/null; then exit 1; fi
    grep -q '录屏失败：' notices
    rm notices "$HOME/not-a-dir"
    kill "$bg"
    echo "PASS: config deletion, filename collisions, codecs, error notices, unwritable dir"

    # 3. Remaining three HUD switch combinations and snapshot hiding.
    export TARGET=2
    export CURSOR='960, 96'
    swaybg -c '#0000ff' &
    bg=$!
    sleep 0.2
    for combo in "true:false" "false:true" "false:false"; do
        timer=${combo%:*}
        corners=${combo#*:}
        cat > "$cfg" <<TOML
[recording]
notify_on_save = false
[recording.hud]
timer = $timer
corners = $corners
TOML
        WAYLAND_DEBUG=client env --default-signal=INT "$1" --record 2>client.log &
        owner=$!
        for i in {1..100}; do
            if grep -q 'wl_keyboard@.*\.enter,' client.log; then break; fi
            sleep 0.02
        done
        RECORD=1 "$2" --ignored
        for i in {1..100}; do [[ -e ready ]] && break; sleep 0.02; done
        rm ready
        for i in {1..50}; do
            if [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
            sleep 0.04
        done
        sleep 0.1
        grim -o "HEADLESS-2" -s 1 hud.png
        if [[ $combo == "true:false" ]]; then
            [[ $(magick hud.png -format '%[fx:p{243,33}.r>0.7 && p{75,55}.b>0.9]' info:) == 1 ]]
        elif [[ $combo == "false:true" ]]; then
            [[ $(magick hud.png -format '%[fx:p{243,33}.b>0.9 && p{75,55}.r>0.45]' info:) == 1 ]]
        else
            [[ $(magick hud.png -format '%[fx:p{243,33}.b>0.9 && p{75,55}.b>0.9]' info:) == 1 ]]
            assert_absent 'woom-recording-hud' client.log
        fi
        # Frozen snapshot must always hide any active HUD elements.
        timeout 3s "$1" &
        demo=$!
        sleep 0.3
        grim -o "HEADLESS-2" -s 1 frozen.png
        [[ $(magick frozen.png -format '%[fx:p{243,33}.b>0.9 && p{75,55}.b>0.9]' info:) == 1 ]]
        wtype -k Escape -s 100
        wait "$demo"
        if [[ $combo == "false:true" ]]; then
            sleep 0.15
            grim -o "HEADLESS-2" -s 1 restored.png
            [[ $(magick restored.png -format '%[fx:p{243,33}.b>0.9 && p{75,55}.r>0.45]' info:) == 1 ]]
        fi
        timeout 2s "$1" --record
        wait "$owner"
        echo "PASS: HUD combo timer=$timer corners=$corners"
    done
    kill "$bg"

    # Hold one notification open across the next save, then act on the older one.
    printf '%s\n' '#!/bin/sh' 'for file do :; done' 'echo video > "$file"' > wl-screenrec
    cat > notify-send <<'MOCK'
#!/bin/sh
echo "$*" >> notices
if [ "$ACTION" = wait ]; then cat response; else echo "$ACTION"; fi
MOCK
    printf '%s\n' '#!/bin/sh' 'printf "%s\n" "$@" > selected' > reveal
    printf '%s\n' '#!/bin/sh' 'echo "$*" > dbus-call; exit 1' > gdbus
    printf '%s\n' '#!/bin/sh' 'echo "$1" > folder' > xdg-open
    chmod +x reveal gdbus xdg-open
    cat > "$cfg" <<'TOML'
[recording]
directory = "~/my clips"
filename = "录 #1 100% & $(touch injected)"
reveal_command = ["reveal", "one arg", "{file}"]
TOML
    mkfifo response
    wl-copy original
    ACTION=wait timeout 2s "$1" --record-full
    wait_for_file notices
    grep -qF -- '-A default=Reveal -A copy=Copy -A reveal=Reveal' notices
    grep -qF '&amp;' notices
    [[ $(wl-paste -n) == original && $("$1" --status | jq -r .state) == idle ]]
    rm notices
    sed -i '/reveal_command/d' "$cfg"
    ACTION=copy "$1" --record-full
    check_clipboard() {
        for i in {1..100}; do
            if wl-paste -n -t text/uri-list 2>/dev/null | cmp -s - <(printf '%s\r\n' "$1"); then return 0; fi
            sleep 0.02
        done
        echo "Missing clipboard URI $1" >&2
        return 1
    }
    uri="file://$HOME/my%20clips/%E5%BD%95%20%231%20100%25%20%26%20%24%28touch%20injected%29"
    check_clipboard "$uri-1.mp4"
    timeout 2s sh -c 'echo default > response'
    wait_for_file selected
    printf '%s\n' 'one arg' "$HOME/my clips/录 #1 100% & \$(touch injected).mp4" | diff - selected
    [[ ! -e injected && ! -e dbus-call ]]
    ACTION=reveal "$1" --record-full
    wait_for_file folder
    grep -qF "ShowItems ['$uri-2.mp4']" dbus-call
    [[ $(cat folder) == "$HOME/my clips" ]]
    check_clipboard "$uri-1.mp4"
    rm notices
    printf 'notify_on_save = false\ncopy_on_save = true\n' >> "$cfg"
    "$1" --record-full
    check_clipboard "$uri-3.mp4"
    [[ ! -e notices ]]
    printf '%s\n' '#!/bin/sh' 'exit 1' > wl-copy
    chmod +x wl-copy
    "$1" --record-full
    wait_for_file notices
    grep -q '录屏已保存，但文件复制失败' notices
    [[ -s "$HOME/my clips/录 #1 100% & \$(touch injected)-4.mp4" ]]
    check_clipboard "$uri-3.mp4"
    echo "PASS: Copy, Reveal, notification snapshot, folder fallback, silent auto-copy and copy failure"
else
    # Record the exact options sent to the real encoder. A target bitrate is not a file-size guarantee.
    export REAL_RECORDER
    REAL_RECORDER=$(command -v wl-screenrec)
    cat > wl-screenrec <<'WRAPPER'
#!/bin/bash
printf '%s\n' "$@" > args
exec "$REAL_RECORDER" "$@"
WRAPPER
    chmod +x wl-screenrec
    cat > "$cfg" <<'TOML'
[recording]
directory = "~/custom clips"
filename = "Woom-{mode}-{date}_{time}"
max_fps = 30
bitrate_mbps = 20
capture_cursor = false
notify_on_save = false
TOML
    export CURSOR='800, 100'
    swaybg -c '#0000ff' &
    bg=$!
    sleep 0.2
    "$1" --record-full 2>client.log &
    owner=$!
    for i in {1..80}; do
        if [[ -S woom-record-$WAYLAND_DISPLAY.sock ]] &&
            [[ $("$1" --status | jq -r .state) == recording ]]; then break; fi
        sleep 0.05
    done
    "$1" --status | jq -e '.state == "recording"' || { tail -30 client.log; exit 1; }
    # Move Woom's own crosshair so the compositor has new frames even with --no-cursor.
    timeout 5s "$1" --region &
    demo=$!
    sleep 0.25
    TARGET=2 RECORD_MOTION=1 "$2" --ignored
    wtype -k Escape -s 100
    wait "$demo"
    kill "$bg"
    swaybg -c '#00ff00' &
    bg=$!
    sleep 0.4
    timeout 2s "$1" --record
    wait "$owner" || { tail -30 client.log; exit 1; }
    [[ ! -e notices ]]
    files=("$HOME/custom clips"/Woom-full-*.mp4)
    [[ ${#files[@]} == 1 && -s ${files[0]} ]]
    actual=$(ffprobe -v error -show_entries stream=width,height -of csv=p=0:s=x "${files[0]}")
    [[ $actual == 640x480 ]] || { echo "Expected 640x480, got $actual"; exit 1; }
    kill "$bg"
    printf '%s\n' --output=HEADLESS-2 --max-fps 30 --bitrate 2500000B --no-cursor -f "${files[0]}" | diff -u - args
    ffmpeg -v error -xerror -i "${files[0]}" -fps_mode passthrough -enc_time_base demux -f null -
    ffprobe -v error -show_entries frame=best_effort_timestamp_time -of csv=p=0 "${files[0]}" |
        awk -F, '
            /^[0-9]/ {
                if (!n) first=$1
                else if ($1 <= last) invalid=1
                n++
                last=$1
            }
            END {
                print n, "frames in", last-first, "seconds"
                # Allow for rounding at the start and end of the clip.
                exit (invalid || n < 10 || n > (last-first)*30+2)
            }'
    echo "PASS: GPU custom path, encoder arguments, decodable video, frame count within cap, quiet save"
fi

kill "$keyboard" 2>/dev/null || true
SESSION
