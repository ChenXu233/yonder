#!/bin/sh
set -eu

TAG=${CNB_BRANCH:-}
if [ -z "$TAG" ]; then TAG=$CNB_TAG; fi
VERSION=$(printf '%s' "$TAG" | sed 's/^v//')
OUT=release-assets
mkdir -p "$OUT"

python3 packaging/release/build.py --out "$OUT"

# Stable asset names for the Release page.
cp "target/dist/Yonder-v$VERSION-windows-x86_64.exe" \
   "$OUT/Yonder-v$VERSION-windows-x86_64.exe"
cp server/target-sig/release/yonder-server.exe \
   "$OUT/yonder-server-v$VERSION-windows-x86_64.exe"
cp "target/dist/Yonder-v$VERSION-android-arm64.apk" "$OUT/Yonder-v$VERSION-android-arm64.apk"
cp "target/dist/Yonder-v$VERSION-android-arm32.apk" "$OUT/Yonder-v$VERSION-android-arm32.apk"
cp "$OUT/yonder-server-$VERSION-linux.tar.gz" \
   "$OUT/yonder-server-v$VERSION-linux.tar.gz"
cp "$OUT"/Yonder-"$VERSION"-*.zip "$OUT/Yonder-v$VERSION-full.zip"
rm -f "$OUT/yonder-server-$VERSION-linux.tar.gz" "$OUT"/Yonder-"$VERSION"-*.zip

# Corresponding source for AGPL/LGPL compliance.
git archive --format=zip --prefix="Yonder-$TAG/" \
    -o "$OUT/Yonder-$TAG-source.zip" HEAD

python3 scripts/ci/release_notes.py --tag "$TAG" \
    --out "$OUT/release-notes.md" --assets-dir "$OUT"

cd "$OUT"
sha256sum *.exe *.tar.gz *.zip *.apk > SHA256SUMS.txt
