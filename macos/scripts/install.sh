#!/bin/zsh
# A Skykeep Mac-app Release-buildje és telepítése az /Applications mappába.
#
#   macos/scripts/install.sh            # motor + app Release-ben, aztán telepítés
#   macos/scripts/install.sh --no-engine  # a motort nem fordítja újra (ha már Release-ben kész)
#
# Az app a belső lemezen épül (~/Library/Caches/skykeep-xcode/Release), onnan kerül az
# /Applications-be. Csak a saját korábbi példányát cseréli le (azonos bundle ID), és nem
# telepít, amíg az app fut.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BUNDLE_ID="local.skykeep.mac"
OUT="$HOME/Library/Caches/skykeep-xcode/Release"
TARGET="/Applications/Skykeep.app"

if [[ "${1:-}" != "--no-engine" ]]; then
  "$ROOT/macos/scripts/build-engine.sh" release
fi
python3 "$ROOT/macos/scripts/make-strings.py"

echo "App fordítása (Release)…"
LOG="$OUT.log"
mkdir -p "$(dirname "$LOG")"
if ! xcodebuild -project "$ROOT/macos/Skykeep.xcodeproj" -scheme Skykeep -configuration Release \
  -allowProvisioningUpdates CONFIGURATION_BUILD_DIR="$OUT" build >"$LOG" 2>&1; then
  grep -E 'error:' "$LOG" | head -20
  echo "A fordítás nem sikerült, semmi sem települt. Teljes napló: $LOG"
  exit 1
fi
echo "Fordítás kész."
APP="$OUT/Skykeep.app"
[[ -d "$APP" ]] || { echo "Nincs kész app: $APP"; exit 1; }
codesign --verify --strict "$APP"
echo "Aláírás rendben: $(codesign -dv --verbose=2 "$APP" 2>&1 | grep '^Authority=' | head -1)"

if pgrep -f "$TARGET/Contents/MacOS/Skykeep" >/dev/null; then
  echo "A Skykeep fut az /Applications mappából. Lépj ki belőle (⌘Q), aztán futtasd újra."
  exit 1
fi
if [[ -d "$TARGET" ]]; then
  existing="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$TARGET/Contents/Info.plist" 2>/dev/null || true)"
  if [[ "$existing" != "$BUNDLE_ID" ]]; then
    echo "Az $TARGET nem ez az app ($existing). Nem írom felül."
    exit 1
  fi
  rm -rf "$TARGET"
fi
ditto "$APP" "$TARGET"
echo "Telepítve: $TARGET ($(du -sh "$TARGET" | cut -f1))"
