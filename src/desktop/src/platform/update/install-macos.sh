#!/bin/bash
# Embedded by macos.rs. Called twice, before confirmation and after normal exit.
set -euo pipefail
app=$1
stage=$2
next="$stage/iGo.app"
backup="$stage/previous.app"
[[ $app == /*.app && $stage == "${app%/*}"/.igo-update-* && -d $stage && ! -L $stage ]]
[[ ! -e $backup && ! -L $backup ]]

check_bundle() {
    local path=$1 plist="$1/Contents/Info.plist"
    [[ -d $path && ! -L $path && -x "$path/Contents/MacOS/iGo" ]]
    local links
    links=$(find "$path" -type l -print)
    [[ -z $links ]]
    [[ $(plutil -extract CFBundleIdentifier raw "$plist") == local.igo.rewrite ]]
    [[ $(plutil -extract CFBundleExecutable raw "$plist") == iGo ]]
    [[ $(plutil -extract IGoVersion raw "$plist") == "$2" ]]
    codesign --verify --strict --all-architectures "$path"
}
check_pair() {
    local signing team
    check_bundle "$app" "$1"
    check_bundle "$next" "$2"
    [[ ! -e "$next/Contents/Resources/dictionary" ]]
    # Never downgrade a Developer ID installation to an ad-hoc signature.
    signing=$(codesign -dv "$app" 2>&1)
    team=$(printf '%s\n' "$signing" | sed -n 's/^TeamIdentifier=//p')
    if [[ $team != 'not set' && $signing != *"Signature=adhoc"* ]]; then
        [[ $team =~ ^[A-Z0-9]{10}$ ]]
        codesign --verify --strict --all-architectures \
            -R="anchor apple generic and certificate leaf[subject.OU] = \"$team\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists" "$next"
    fi
}

# The signed release stays untouched. Preserve a verified local dictionary
# outside the app, and never replace even one file in an existing directory.
valid_dictionary() {
    local dir=$1 hash
    local files
    [[ -d $dir && ! -L $dir ]] || return 1
    shopt -s nullglob dotglob
    files=("$dir"/*)
    shopt -u nullglob dotglob
    [[ ${#files[@]} == 2 &&
       -f "$dir/zh-en.isd" && ! -L "$dir/zh-en.isd" &&
       -f "$dir/NOTICE.txt" && ! -L "$dir/NOTICE.txt" ]] || return 1
    hash=$(shasum -a 256 <"$dir/zh-en.isd") || return 1
    grep -Fqix "zh-en.isd SHA-256 ${hash%% *}" "$dir/NOTICE.txt"
}
same_dictionary() {
    valid_dictionary "$1" &&
    cmp -s "$source/zh-en.isd" "$1/zh-en.isd" &&
    cmp -s "$source/NOTICE.txt" "$1/NOTICE.txt"
}
preserve_dictionary() {
    local source="$app/Contents/Resources/dictionary" support root target path
    if [[ ! -e $source && ! -L $source ]]; then return 0; fi
    valid_dictionary "$source" || exit 20
    [[ ${HOME:-} == /* ]] || exit 22
    support="$HOME/Library/Application Support"
    root="$support/iGo"
    target="$root/dictionary"
    for path in "$HOME" "$HOME/Library" "$support" "$root" "$target"; do
        [[ ! -L $path && ( ! -e $path || -d $path ) ]] || exit 21
    done
    if [[ -d $target ]]; then
        same_dictionary "$target" || exit 21
        return 0
    fi
    [[ -d $support && ( ( -d $root && -w $root ) || ( ! -e $root && -w $support ) ) ]] || exit 22
    if [[ $1 == check ]]; then return 0; fi
    umask 077
    if [[ ! -d $root ]]; then mkdir "$root" || exit 22; fi
    copy=$(mktemp -d "$root/.igo-dictionary-XXXXXXXX") || exit 22
    cp "$source/zh-en.isd" "$source/NOTICE.txt" "$copy/" || exit 22
    same_dictionary "$copy" || exit 22
    [[ ! -e $target && ! -L $target ]] || exit 21
    mv -n "$copy" "$target" || exit 22
    [[ ! -d $copy ]] || exit 21
    copy=
    same_dictionary "$target" || exit 22
}

# Pin both bundles across the time spent waiting for the user to confirm.
old_proof() {
    stat -f '%d:%i' "$stage" "$app" &&
    shasum -a 256 <"$app/Contents/MacOS/iGo"
}
proof() {
    old_proof &&
    stat -f '%d:%i' "$next" &&
    shasum -a 256 <"$next/Contents/MacOS/iGo"
}
if [[ $# == 4 ]]; then
    check_pair "$3" "$4"
    preserve_dictionary check
    proof
    exit 0
fi

[[ $# == 6 && $5 =~ ^[1-9][0-9]*$ ]]
stage_id=$(stat -f '%d:%i' "$stage")
[[ $stage_id == "${6%%$'\n'*}" ]]
expected=$6
copy=
exited=false
installed=false
recover() {
    local reason=$?
    trap - EXIT
    set +e
    if [[ -n $copy && -d $copy && ! -L $copy ]]; then rm -r "$copy"; fi
    # Never delete the backup on a failed restore or overwrite an unexpected app.
    if [[ ! -L $stage && $(stat -f '%d:%i' "$stage") == "$stage_id" ]]; then
        if $installed && [[ ! -e $next && ! -L $next && $(stat -f '%d:%i' "$app") == "$next_id" ]]; then
            mv "$app" "$next"
        fi
        if [[ -d $backup && ! -e $app && ! -L $app ]]; then
            mv "$backup" "$app"
        fi
        if [[ -e $backup || -L $backup ]]; then
            open -R "$backup"
        else
            # This also covers an update that changed after confirmation.
            if $exited && [[ ! -L $app && $expected == "$(old_proof)"$'\n'* ]] &&
                    codesign --verify --strict --all-architectures "$app"; then
                open "$app"
            fi
            rm -r "$stage"
        fi
    fi
    if [[ $reason == 20 || $reason == 21 || $reason == 22 ]]; then
        osascript -e 'display alert "无法保留本地词包，已停止更新" message "请核对原词包、应用支持目录中的词包与写入权限。"'
    else
        osascript -e 'display alert "iGo 更新未完成" message "请检查安装目录与权限，或从 GitHub 发布页手动更新。"'
    fi
    exit 1
}
trap recover EXIT
for ((i=0; i<300; ++i)); do
    if ! kill -0 "$5" 2>/dev/null; then break; fi
    sleep 0.2
done
if kill -0 "$5" 2>/dev/null; then exit 1; fi
exited=true
check_pair "$3" "$4"
[[ $(proof) == "$6" ]]
preserve_dictionary copy
old_id=$(stat -f '%d:%i' "$app")
next_id=$(stat -f '%d:%i' "$next")
mv "$app" "$backup"
[[ ! -e $app && ! -L $app ]]
mv "$next" "$app"
installed=true
[[ ! -L $app && $(stat -f '%d:%i' "$app") == "$next_id" ]]
# open alone only confirms dispatch. Keep a Launch Services observer while
# the exact executable starts and reject an immediate exit, even status 0.
open -n -W "$app" &
observer=$!
for ((i=0; i<30; ++i)); do
    kill -0 "$observer" 2>/dev/null || exit 1
    if lsof -nP -a -d txt -t "$app/Contents/MacOS/iGo" >/dev/null 2>&1; then break; fi
    sleep 0.3
done
sleep 2
kill -0 "$observer" 2>/dev/null || exit 1
# Only stop this shell's one background job (open -W), never iGo itself.
kill -TERM %+ 2>/dev/null || exit 1
wait "$observer" 2>/dev/null || true
trap - EXIT
[[ ! -L $stage && $(stat -f '%d:%i' "$stage") == "$stage_id" ]]
[[ ! -L $backup && $(stat -f '%d:%i' "$backup") == "$old_id" ]]
rm -r "$stage"
