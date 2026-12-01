#!/bin/sh
# SKELETON, never run (no Apple certificate, no Mac): sign, notarise and staple a built
# meninx.app (docs/platforms.md "Signing and notarisation"). The bundle itself comes from the macOS
# bundle step (docs/platforms.md "App bundle layout"); this script does not build it.
#
#   MENINX_SIGN_ID="Developer ID Application: <name> (<team>)" \
#   MENINX_NOTARY_PROFILE=<keychain profile from `xcrun notarytool store-credentials`> \
#   sh scripts/macos-sign.sh path/to/meninx.app
#
# Order: inside out (frameworks and helpers before the app), hardened runtime everywhere. The
# helpers run Chromium (V8 JIT): they get CEF's usual entitlements. To check on a Mac:
# `codesign --verify --deep --strict --verbose=2 meninx.app`, `spctl -a -vv meninx.app`, then a
# downloaded (quarantined) copy opens without a Gatekeeper prompt.

set -eu
app=${1:?usage: macos-sign.sh path/to/meninx.app}
id=${MENINX_SIGN_ID:?set MENINX_SIGN_ID (a Developer ID Application identity)}
profile=${MENINX_NOTARY_PROFILE:?set MENINX_NOTARY_PROFILE (xcrun notarytool store-credentials)}

ent=$(mktemp -t meninx-entitlements)
trap 'rm -f "$ent"' EXIT
cat >"$ent" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>com.apple.security.cs.allow-jit</key><true/>
  <key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/>
  <key>com.apple.security.cs.disable-library-validation</key><true/>
</dict></plist>
EOF

sign() {
    echo "signing $1"
    codesign --force --timestamp --options runtime --entitlements "$ent" --sign "$id" "$1"
}

fw="$app/Contents/Frameworks"
# The CEF framework's libraries, then the framework.
find "$fw/Chromium Embedded Framework.framework" -name '*.dylib' -print | while IFS= read -r f; do sign "$f"; done
sign "$fw/Chromium Embedded Framework.framework"
# The helper apps (meninx Helper.app, (GPU), (Renderer), (Plugin), (Alerts)).
for h in "$fw"/*Helper*.app; do
    [ -d "$h" ] && sign "$h"
done
# The server next to the app (docs/platforms.md: Contents/MacOS/meninx-server), then the app.
[ -f "$app/Contents/MacOS/meninx-server" ] && sign "$app/Contents/MacOS/meninx-server"
sign "$app"
codesign --verify --deep --strict --verbose=2 "$app"

zip=$(mktemp -d)/meninx.zip
ditto -c -k --keepParent "$app" "$zip"
xcrun notarytool submit "$zip" --keychain-profile "$profile" --wait
xcrun stapler staple "$app"
echo "signed, notarised and stapled: $app"
