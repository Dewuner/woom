body=$1 uri=$2 folder=$3 auto_copy=$4 notify=$5
shift 5

copy_file() {
    printf '%s\r\n' "$uri" | wl-copy --type text/uri-list ||
        notify-send -a Woom Woom '录屏已保存，但文件复制失败，请检查 wl-copy'
}

if [ "$auto_copy" = true ]; then copy_file; fi
[ "$notify" = true ] || exit 0

action=$(timeout 12s notify-send -a Woom -e -t 10000 \
    -A default=Reveal -A copy=Copy -A reveal=Reveal Woom "$body") || {
    [ "$?" = 124 ] || notify-send -a Woom Woom "$body"
    exit 0
}
case "$action" in
    copy) copy_file ;;
    default|reveal)
        if [ "$#" -gt 0 ]; then
            env -- "$@"
        else
            gdbus call --session --dest org.freedesktop.FileManager1 \
                --object-path /org/freedesktop/FileManager1 \
                --method org.freedesktop.FileManager1.ShowItems "['$uri']" "" ||
                xdg-open "$folder"
        fi || notify-send -a Woom Woom '录屏已保存，但无法打开文件位置'
        ;;
esac
