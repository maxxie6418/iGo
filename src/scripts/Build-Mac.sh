#!/bin/bash
# Apple 芯片本机开发包或双架构通用包，默认随附本地中英词典。
set -euo pipefail

fail() { printf '%s\n' "$*" >&2; exit 1; }
[[ $(uname -s) == Darwin ]] || fail "请在 macOS 上运行。"
mode=local
edition=dictionary
for option in "$@"; do
    case "$option" in
        --no-build|--universal)
            [[ $mode == local ]] || fail "只能指定一种构建模式。"
            mode=$option ;;
        --lite) edition=lite ;;
        *) fail "用法：Build-Mac.sh [--no-build | --universal] [--lite]" ;;
    esac
done
[[ $(uname -m) == arm64 || $mode == --universal ]] || fail "Intel Mac 请使用 --universal。"

root=$(cd "$(dirname "$0")/../.." && pwd -P)
cd "$root/src"
identifier=local.igo.rewrite
# The release packager supplies a fresh, private directory. A lite build must
# never replace the developer's local bundle (which may include a dictionary).
destination=${IGO_MAC_PACKAGE_DIR:-"$root/releases"}
output="$destination/iGo.app"
if [[ -n ${IGO_MAC_PACKAGE_DIR:-} ]]; then
    [[ $destination == /* && -d "$destination" && ! -e "$output" && ! -L "$output" ]] ||
        fail "打包需要独立的空应用路径。"
fi
dictionary="$root/.tmp/dictionary"
if [[ $edition == dictionary && ! -e "$dictionary/zh-en.isd" && ! -L "$dictionary/zh-en.isd" ]]; then
    /usr/bin/python3 "$root/src/scripts/Build-Dictionary.py"
fi

# 版本和目标目录都从同一 Cargo 工作区获取，兼容 CARGO_TARGET_DIR。
metadata=$(cargo metadata --locked --no-deps --format-version 1 | /usr/bin/python3 -c '
import json, sys
workspace = json.load(sys.stdin)
print(next(p["version"] for p in workspace["packages"] if p["name"] == "igo-desktop"))
print(workspace["target_directory"])
')
version=${metadata%%$'\n'*}
binary="${metadata#*$'\n'}/release/iGo"
if [[ $mode != --no-build ]]; then
    cargo build --release --locked -p igo-desktop
fi
[[ -f "$binary" && -x "$binary" && ! -L "$binary" ]] || fail "未找到可执行文件 $binary"
if [[ $mode == --universal ]]; then
    other=aarch64-apple-darwin
    if [[ $(uname -m) == arm64 ]]; then other=x86_64-apple-darwin; fi
    cargo build --release --locked -p igo-desktop --target "$other"
    second="${metadata#*$'\n'}/$other/release/iGo"
else
    lipo "$binary" -verify_arch arm64
fi

[[ ! -L "$destination" ]] || fail "输出目录不能是符号链接。"
mkdir -p "$destination"
stage=$(mktemp -d "$destination/.igo-build.XXXXXXXX")
cleanup() {
    if [[ -d "$stage/previous.app" && ! -e "$output" ]]; then
        mv "$stage/previous.app" "$output" || return 1
    fi
    rm -r "$stage"
}
trap cleanup EXIT
bundle="$stage/iGo.app"
contents="$bundle/Contents"
resources="$contents/Resources"
icons="$stage/iGo.iconset"
mkdir -p "$contents/MacOS" "$resources" "$icons"
if [[ $mode == --universal ]]; then
    lipo -create "$binary" "$second" -output "$contents/MacOS/iGo"
    chmod 755 "$contents/MacOS/iGo"
    lipo "$contents/MacOS/iGo" -verify_arch arm64
    lipo "$contents/MacOS/iGo" -verify_arch x86_64
else
    install -m 755 "$binary" "$contents/MacOS/iGo"
fi

if [[ $edition == dictionary ]]; then
    mkdir "$resources/dictionary"
    for item in zh-en.isd NOTICE.txt; do
        [[ -f "$dictionary/$item" && ! -L "$dictionary/$item" ]] || fail "缺少可验证的词包文件 $item"
        install -m 644 "$dictionary/$item" "$resources/dictionary/$item"
    done
    hash=$(shasum -a 256 < "$resources/dictionary/zh-en.isd" | awk '{print $1}')
    grep -Fqix "zh-en.isd SHA-256 $hash" "$resources/dictionary/NOTICE.txt" || fail "词包和 NOTICE.txt 校验不一致。"
fi

# 与窗口共用 E2 图形，仅为 Dock 保留四周透明边距。
sed 's/width="100" height="100" viewBox="0 0 100 100"/width="1024" height="1024" viewBox="-12 -12 124 124"/' \
    desktop/ui/icons/planet.svg >"$stage/icon.svg"
sips -s format png "$stage/icon.svg" --out "$stage/icon.png" >/dev/null
for size in 16 32 128 256 512; do
    name="$icons/icon_${size}x${size}"
    sips -Z "$size" "$stage/icon.png" --out "$name.png" >/dev/null
    sips -Z "$((size * 2))" "$stage/icon.png" --out "$name@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$resources/iGo.icns"

# Apple 的短版本用三段数字。IGoVersion 保留完整预发行标识。
cat >"$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>$identifier</string>
    <key>CFBundleName</key><string>iGo</string>
    <key>CFBundleExecutable</key><string>iGo</string>
    <key>CFBundleIconFile</key><string>iGo.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${version%%[-+]*}</string>
    <key>CFBundleVersion</key><string>${version%%[-+]*}</string>
    <key>IGoVersion</key><string>$version</string>
    <key>CFBundleDevelopmentRegion</key><string>zh-Hans</string>
    <key>CFBundleLocalizations</key><array><string>zh-Hans</string><string>en</string></array>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSAppleEventsUsageDescription</key><string>启用媒体控制后，iGo 会读取播放状态并按你的操作控制音乐或 Spotify。</string>
    <key>NSDesktopFolderUsageDescription</key><string>iGo 需要读取桌面的文件名和目录名，供你在本机搜索和定位文件。</string>
    <key>NSDocumentsFolderUsageDescription</key><string>iGo 需要读取文稿中的文件名和目录名，供你在本机搜索和定位文件。</string>
    <key>NSDownloadsFolderUsageDescription</key><string>iGo 需要读取下载中的文件名和目录名，供你在本机搜索和定位文件。</string>
    <key>NSRemovableVolumesUsageDescription</key><string>iGo 需要在你选择的移动磁盘目录中搜索和定位文件。</string>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - --timestamp=none "$bundle"
codesign --verify --strict "$bundle"

# 新包就绪并通过签名检查后才替换旧包。拒绝原型、其他产品和被改写的包。
if [[ -e "$output" || -L "$output" ]]; then
    plist="$output/Contents/Info.plist"
    if [[ -L "$output" || $(plutil -extract CFBundleIdentifier raw "$plist") != "$identifier" ||
          $(plutil -extract CFBundleExecutable raw "$plist") != iGo ]] ||
       ! codesign --verify --strict "$output"; then
        fail "无法确认已有应用是完整的 iGo 开发版，未覆盖 $output"
    fi
    if /usr/sbin/lsof -t "$output/Contents/MacOS/iGo" >/dev/null; then
        fail "iGo 正在运行，请用 ⌘Q 退出后重试。"
    fi
    mv "$output" "$stage/previous.app"
fi
mv "$bundle" "$output"
echo "$output"
