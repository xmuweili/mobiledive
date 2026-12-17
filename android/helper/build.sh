#!/usr/bin/env bash
# Builds android/helper/build/mobiledive-helper.apk with the plain Android SDK
# tools (no Gradle): javac -> d8 -> aapt2 -> zipalign -> apksigner.
# Needs ANDROID_HOME (or ~/Library/Android/sdk / ~/Android/Sdk) with a
# platform >= 26 and build-tools, and a JDK (javac, keytool).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
for d in "$sdk" "$HOME/Library/Android/sdk" "$HOME/Android/Sdk"; do
  [ -n "$d" ] && [ -d "$d/build-tools" ] && { sdk="$d"; break; }
done
[ -d "$sdk/build-tools" ] || { echo "Android SDK not found; set ANDROID_HOME" >&2; exit 1; }
bt="$sdk/build-tools/$(ls "$sdk/build-tools" | sort -V | tail -1)"
platform="$(ls -d "$sdk"/platforms/android-* | sort -V | tail -1)"
jar="$platform/android.jar"
out="$here/build"
rm -rf "$out" && mkdir -p "$out/classes" "$out/dex"

javac -source 8 -target 8 -Xlint:-options -encoding UTF-8 \
  -bootclasspath "$jar" -classpath "$jar" -d "$out/classes" \
  $(find "$here/src" -name '*.java')
"$bt/d8" --release --min-api 26 --lib "$jar" --output "$out/dex" $(find "$out/classes" -name '*.class')
"$bt/aapt2" link -o "$out/unsigned.apk" -I "$jar" --manifest "$here/AndroidManifest.xml"
(cd "$out/dex" && zip -q "$out/unsigned.apk" classes.dex)
"$bt/zipalign" -f 4 "$out/unsigned.apk" "$out/aligned.apk"

# A local signing key, created once and kept out of git. The helper is only
# ever installed by you, on your own test phones.
key="${MOBILEDIVE_HELPER_KEYSTORE:-$here/.keystore}"
if [ ! -f "$key" ]; then
  keytool -genkeypair -keystore "$key" -storepass mobiledive -keypass mobiledive \
    -alias helper -keyalg RSA -keysize 2048 -validity 10000 \
    -dname "CN=mobiledive helper" >/dev/null 2>&1
fi
"$bt/apksigner" sign --ks "$key" --ks-pass pass:mobiledive --ks-key-alias helper \
  --out "$out/mobiledive-helper.apk" "$out/aligned.apk"
rm -f "$out/unsigned.apk" "$out/aligned.apk" "$out/mobiledive-helper.apk.idsig"
echo "$out/mobiledive-helper.apk"
