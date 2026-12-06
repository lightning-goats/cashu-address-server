package com.cashu.me.Core

fun main(args: Array<String>) {
    val spendingKey = if (args.singleOrNull() == "unlocked") null
        else "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
    println(PaymentRequestBuilder.build(
        id = "synthetic-wallet",
        amount = null,
        unit = "sat",
        mints = emptyList(),
        description = null,
        nostrPubkeyHex = "c6047f9441ed7d6d3045406e95c07cd85c778e4b8cef3ca7abac09b95c709ee5",
        relays = listOf("wss://relay.example.com"),
        p2pkPubkeyHex = spendingKey,
    ))
}
