// The fixture calls PaymentRequestBuilder directly with a deterministic ID.
package com.cashu.me.Models

object CashuRequest {
    fun newId(): String = error("The synthetic fixture supplies its own ID")
}
