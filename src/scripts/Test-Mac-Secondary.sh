#!/bin/bash
# Keep the native harness out of the active app, even on first launch.
set -euo pipefail
[[ $(uname -s) == Darwin ]] || { echo "仅支持 macOS" >&2; exit 1; }
cd "$(dirname "$0")/../.."
mkdir -p .tmp
stage=$(mktemp -d "$PWD/.tmp/secondary.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/Contents/MacOS" "$stage/Contents/Resources"
exe=$(cargo test --manifest-path src/Cargo.toml --release --locked -p igo-desktop \
    --test desktop --no-run --message-format=json-render-diagnostics | /usr/bin/python3 -c '
import json, sys
items = [json.loads(line) for line in sys.stdin]
print(next(i["executable"] for i in items if i.get("target", {}).get("name") == "desktop" and i.get("executable")))')
install -m 755 "$exe" "$stage/Contents/MacOS/check"
args=(--mac-window --secondary-screen)
dict=releases/iGo.app/Contents/Resources/dictionary
if [[ -f "$dict/zh-en.isd" ]]; then
    cp -R "$dict" "$stage/Contents/Resources/"
    args+=(--bundled-dictionary)
fi
"$stage/Contents/MacOS/check" "${args[@]}"
