#!/usr/bin/env bash
set -euo pipefail

wallet=${1:?Pass the Cashu Wallet v1.0.2 checkout}
dependencies=$(realpath -- "${2:?Pass the Kotlin serialization JAR directory}")
output=$(realpath -m -- "${3:?Pass the path for the generated codec JAR}")
wallet_revision=46ae1d3b5565de29c23b3e030601566d12a37039
[[ "$(git -C "$wallet" rev-parse HEAD)" == "$wallet_revision" ]]
(
    cd "$dependencies"
    sha256sum --status --strict --check <<'EOF'
3565b6d4d789bf70683c45566944287fc1d8dc75c23d98bd87d01059cc76f2b3  kotlinx-serialization-core-jvm-1.8.1.jar
8769e5647557e3700919c32d508f5c5dad53c5d8234cd10846354fbcff14aa24  kotlinx-serialization-json-jvm-1.8.1.jar
EOF
)
classpath="$dependencies/kotlinx-serialization-core-jvm-1.8.1.jar:$dependencies/kotlinx-serialization-json-jvm-1.8.1.jar"
source=android/app/src/main/java/com/cashu/me/Core/CashuRequestListener.kt
build=$(mktemp -d)
trap 'rm -rf -- "$build"' EXIT
git -C "$wallet" show "$wallet_revision:$source" > "$build/listener.kt"
codec="$build/ReceiveCodec.kt"
{
    sed -n -e '/^import java\.util\.Base64$/p' -e '/^import kotlinx\.serialization\./p' "$build/listener.kt"
    printf '\nclass CashuRequestListener {\n'
    # The listener's payload type and companion compile on a plain JVM.
    sed -n '/^    data class PaymentPayloadToken(/,/^}/p' "$build/listener.kt"
    cat <<'EOF'

fun main() {
    val payload = CashuRequestListener.paymentPayloadToToken(System.`in`.bufferedReader().readText())
    println(requireNotNull(payload.requestId))
    println(payload.token)
}
EOF
} > "$codec"
kotlinc "$codec" -classpath "$classpath" -include-runtime -d "$output"
printf '%s:%s\n' "$output" "$classpath"
