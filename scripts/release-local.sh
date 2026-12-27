#!/bin/sh
# Build the desktop and Android apps locally and attach them to the GitHub
# release for the current package.json version.
#
# Flow (see README): bump the version, commit, push main and the v<version>
# tag (that starts the Codemagic iOS job via its webhook), then run
# `npm run release:local`. This creates/updates the release with the locally
# built AppImage, Windows installer and Android APK right away; the iOS job
# adds the IPA to the same release when its build finishes, so nobody has to
# wait for iOS.
#
# If CODEMAGIC_API_TOKEN is set (Codemagic → Teams → Integrations → Codemagic
# API), the iOS workflow is also triggered from here explicitly, so the build
# runs even when the tag push webhook did not fire. Set SKIP_CODEMAGIC=1 to
# publish the local builds without starting an iOS build.
set -e
cd "$(dirname "$0")/.."

# Optional local secrets, e.g. CODEMAGIC_API_TOKEN (see .env.example). The
# file is gitignored; values are exported to the commands run below.
if [ -f .env ]; then
  set -a
  . ./.env
  set +a
fi

VERSION=$(node -p "require('./package.json').version")
TAG="v$VERSION"

if ! git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
  echo "tag $TAG does not exist yet: create and push it first (git tag $TAG && git push origin $TAG)" >&2
  exit 1
fi

echo "== Linux AppImage =="
npm run build:appimage

echo "== Windows NSIS installer (cross-compiled) =="
npm run build:windows-cross

echo "== Android APK =="
sh scripts/build-android.sh

# newest build of each (old versions stay in target/)
APPIMAGE=$(ls -t desktop/target/release/bundle/appimage/*_amd64.AppImage | head -1)
NSIS=$(ls -t desktop/target/x86_64-pc-windows-gnu/release/bundle/nsis/*.exe | head -1)
APK=android/app/build/outputs/apk/release/app-release.apk

echo "== publishing $TAG =="
gh release view "$TAG" >/dev/null 2>&1 \
  || gh release create "$TAG" --title "WebGames Store $TAG" --generate-notes
gh release upload "$TAG" "$APPIMAGE" "$NSIS" "$APK" --clobber
echo "Uploaded:"
printf '  %s\n' "$APPIMAGE" "$NSIS" "$APK"
CODEMAGIC_APP_ID=6b3118e1e7144673da124f98
if [ -n "${CODEMAGIC_API_TOKEN:-}" ] && [ "${SKIP_CODEMAGIC:-0}" != "1" ]; then
  echo "== triggering Codemagic iOS build =="
  curl -sS -X POST "https://codemagic.io/api/v3/apps/$CODEMAGIC_APP_ID/builds" \
    -H "Content-Type: application/json" \
    -H "x-auth-token: $CODEMAGIC_API_TOKEN" \
    -d "{\"workflow_id\":\"ios-unsigned-ipa\",\"tag\":\"$TAG\"}" \
    | node -e 'let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{try{const j=JSON.parse(s);const id=j?.data?.id;console.log(id?`Codemagic build started: https://codemagic.io/app/${"6b3118e1e7144673da124f98"}/build/${id}`:s)}catch{console.log(s)}})'
else
  echo "CODEMAGIC_API_TOKEN not set; relying on the tag-push webhook for the iOS build."
fi
echo "The iOS IPA is added to $TAG by the Codemagic 'iOS unsigned IPA' workflow when it finishes."
