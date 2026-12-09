#!/bin/zsh
# A Skykeep motor (quince-mobile) macOS-re, Apple Siliconra: statikus könyvtár + Swift-kötés,
# egy XCFramework-be csomagolva, amit az Xcode-projekt közvetlenül használ.
#
#   macos/scripts/build-engine.sh            # debug
#   macos/scripts/build-engine.sh release    # release
#
# Kimenet: macos/Engine/SkykeepEngineFFI.xcframework és macos/Engine/Generated/quince_mobile.swift
# (egyik sincs commitolva). A fordítási mappa a belső lemezen van, nem a külső köteten.
set -euo pipefail

PROFILE="${1:-debug}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/Library/Caches/skykeep-target}"
TARGET=aarch64-apple-darwin
# Az Xcode-projekttel azonos minimum (a Rust és a C-függőségek, pl. sqlite, ring is ehhez fordul).
export MACOSX_DEPLOYMENT_TARGET=15.0
OUT="$ROOT/macos/Engine"

cd "$ROOT"
FLAGS=(-p quince-mobile --lib --target "$TARGET")
[[ "$PROFILE" == release ]] && FLAGS+=(--release)

# Statikus könyvtár a Cargo.toml módosítása nélkül (az Android-build crate-type-ja marad).
cargo rustc "${FLAGS[@]}" --crate-type staticlib
LIB_DIR="$CARGO_TARGET_DIR/$TARGET/$PROFILE"

# A kötést a dinamikus könyvtár metaadataiból olvassa a bindgen.
cargo rustc "${FLAGS[@]}" --crate-type cdylib
GEN="$CARGO_TARGET_DIR/swift-bindings"
rm -rf "$GEN"
cargo run -q -p uniffi-bindgen -- generate \
  --library "$LIB_DIR/libquince_mobile.dylib" --language swift --out-dir "$GEN"

HEADERS="$CARGO_TARGET_DIR/swift-headers"
rm -rf "$HEADERS" && mkdir -p "$HEADERS"
cp "$GEN/quince_mobileFFI.h" "$HEADERS/"
cp "$GEN/quince_mobileFFI.modulemap" "$HEADERS/module.modulemap"

mkdir -p "$OUT/Generated"
rm -rf "$OUT/SkykeepEngineFFI.xcframework"
xcodebuild -create-xcframework \
  -library "$LIB_DIR/libquince_mobile.a" -headers "$HEADERS" \
  -output "$OUT/SkykeepEngineFFI.xcframework" >/dev/null
cp "$GEN/quince_mobile.swift" "$OUT/Generated/"

echo "Kész ($PROFILE): $OUT/SkykeepEngineFFI.xcframework"
