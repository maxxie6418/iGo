#!/bin/bash
# Build the distribution ZIP separately from releases/iGo.app and local data.
set -euo pipefail
fail() { printf '%s\n' "$*" >&2; exit 1; }
[[ $# == 1 && -n $1 ]] || fail "用法：bash src/scripts/Package-Mac.sh <输出目录>"
[[ $(uname -s) == Darwin ]] || fail "请在 macOS 上运行。"
identity=${IGO_MAC_SIGN_IDENTITY:-}
profile=${IGO_MAC_NOTARY_PROFILE:-}
if [[ -n $identity || -n $profile ]]; then
    [[ -n $identity && -n $profile ]] ||
        fail "请同时提供 IGO_MAC_SIGN_IDENTITY 和 IGO_MAC_NOTARY_PROFILE。"
else
    echo "警告：当前包仅有临时签名，未经 Apple 公证，首次打开可能被系统阻止。" >&2
fi

root=$(cd "$(dirname "$0")/../.." && pwd -P)
[[ ! -L "$1" ]] || fail "输出目录不能是符号链接。"
mkdir -p "$1"
dest=$(cd "$1" && pwd -P)
stage=$(mktemp -d "$dest/.igo-package.XXXXXXXX")
trap 'rm -r "$stage"' EXIT
IGO_MAC_PACKAGE_DIR="$stage" bash "$root/src/scripts/Build-Mac.sh" --universal --lite
app="$stage/iGo.app"
version=$(plutil -extract IGoVersion raw "$app/Contents/Info.plist")
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z0-9.-]+)?$ ]] || fail "无效的发布版本。"
zip="iGo-v$version-macos-universal-lite.zip"
[[ ! -e "$dest/$zip" && ! -L "$dest/$zip" ]] || fail "输出包已存在。"
[[ ! -e "$app/Contents/Resources/dictionary" ]] || fail "公开包不能包含本地词典。"

archive() { ditto -c -k --sequesterRsrc --keepParent "$app" "$1"; }
if [[ -n $identity ]]; then
    # Keep media-control Apple Events subject to the normal user consent prompt.
    cat >"$stage/entitlements.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
    <key>com.apple.security.automation.apple-events</key><true/>
</dict></plist>
PLIST
    codesign --force --sign "$identity" --options runtime --timestamp \
        --entitlements "$stage/entitlements.plist" "$app"
    codesign --verify --strict --all-architectures \
        -R='anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$app"
    archive "$stage/notary.zip"
    xcrun notarytool submit "$stage/notary.zip" --keychain-profile "$profile" --wait
    xcrun stapler staple "$app"
fi

# Test the actual bytes that users will extract, including the stapled ticket.
archive "$stage/$zip"
verify=$(mktemp -d "$stage/.igo-update-XXXXXXXX")
ditto -x -k "$stage/$zip" "$verify"
check="$verify/iGo.app"
# Run the exact preflight embedded in iGo against the extracted copy. With
# four arguments it only checks the two bundles and cannot perform a swap.
/bin/bash -p "$root/src/desktop/src/platform/update/install-macos.sh" \
    "$app" "$verify" "$version" "$version" >/dev/null
lipo "$check/Contents/MacOS/iGo" -verify_arch arm64 x86_64
if [[ -n $identity ]]; then
    xcrun stapler validate "$check"
    spctl --assess --type execute "$check"
fi
ln "$stage/$zip" "$dest/$zip"
echo "$dest/$zip"
