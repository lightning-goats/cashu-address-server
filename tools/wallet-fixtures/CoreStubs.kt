// Android UI/service types needed to compile the upstream builder on a JVM.
package com.cashu.me.Core

class Value<T>(val value: T)
class NostrState(val isInitialized: Boolean = false, val publicKeyHex: String = "")
class NostrService {
    val state = Value(NostrState())
    fun currentPrivateKey(): String? = null
}
class WalletSettings(val nostrRelays: List<String> = emptyList(), val enablePaymentRequests: Boolean = false)
class KeyInfo(val publicKey: String)
class SettingsManager {
    val state = Value(WalletSettings())
    fun primaryP2PKKeyInfo(): KeyInfo? = null
}
