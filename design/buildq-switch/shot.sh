#!/bin/sh
# Pictures of index.html, without a window: sh shot.sh
cd "$(dirname "$0")" && "/c/Program Files/Google/Chrome/Application/chrome.exe" --headless=new --hide-scrollbars --window-size=1900,3230 --screenshot="$(cygpath -w "$PWD/variants.png")" "file:///$(cygpath -m "$PWD/index.html" | sed 's/ /%20/g')"
