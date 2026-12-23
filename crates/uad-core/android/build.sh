#!/usr/bin/env bash
set -euo pipefail

output=${1:?Usage: build.sh path/to/uad-helper.dex}
android_jar=${ANDROID_JAR:-${ANDROID_HOME:?}/platforms/android-36/android.jar}
d8_jar=${D8_JAR:-${ANDROID_HOME:?}/build-tools/36.0.0/lib/d8.jar}
compiler=$(realpath "$(command -v kotlinc)")
kotlin_home=${KOTLIN_HOME:-${compiler%/bin/kotlinc}}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

kotlinc "$(dirname "$0")/UadHelper.kt" -Werror -Wextra -classpath "$android_jar" -d "$tmp/classes.jar"
cat > "$tmp/rules.pro" <<'EOF'
-keep class UadHelper { public static void main(java.lang.String[]); }
-dontobfuscate
EOF
java -cp "$d8_jar" com.android.tools.r8.R8 --release --min-api 19 \
    --lib "$android_jar" --pg-conf "$tmp/rules.pro" --output "$tmp" \
    "$tmp/classes.jar" "$kotlin_home/lib/kotlin-stdlib.jar" "$kotlin_home"/lib/annotations-*.jar

mkdir -p "$(dirname "$output")"
cp "$tmp/classes.dex" "$output"
