#!/usr/bin/env bash
set -euo pipefail

wallet=${1:?Pass the Cashu Wallet v1.0.5 checkout}
dependencies=$(realpath -- "${2:?Pass the Kotlin serialization JAR directory}")
output=$(realpath -m -- "${3:?Pass the path for the generated codec JAR}")
wallet_revision=5d221c01e41bb07e4e919416d809d85f9f85fd7f
[[ "$(git -C "$wallet" rev-parse HEAD)" == "$wallet_revision" ]]
(
    cd "$dependencies"
    sha256sum --status --strict --check <<'EOF'
db2eb98f585a408970ce726af9dfbaccbdfe5df498ccd9dba9918d208974302d  kotlinx-serialization-core-jvm-1.13.0.jar
389b0dd9b4b952db889c160a2478b1cbe54680804f5315756108389dbe9df251  kotlinx-serialization-json-jvm-1.13.0.jar
EOF
)
classpath="$dependencies/kotlinx-serialization-core-jvm-1.13.0.jar:$dependencies/kotlinx-serialization-json-jvm-1.13.0.jar"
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
