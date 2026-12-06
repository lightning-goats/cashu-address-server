//! Verify the mint's invoice before allowing it onto a payer-facing route.

use std::time::Duration;

use bitcoin::hashes::Hash;
use lightning_invoice::{Bolt11Invoice, Bolt11InvoiceDescriptionRef, Currency};
use secp256k1::PublicKey;
use sha2::{Digest, Sha256};

#[derive(Debug, PartialEq, Eq)]
pub enum InvoiceError {
    Encoding,
    Terms,
    Expiry,
}

#[derive(Debug, PartialEq, Eq)]
pub struct VerifiedInvoice {
    pub payment_hash: [u8; 32],
    pub expires_at: u64,
}

pub struct InvoiceTerms<'a> {
    pub amount_msat: u64,
    pub description: &'a [u8],
    pub currency: Currency,
    pub mint_invoice_key: PublicKey,
    pub current_time: u64,
    pub maximum_lifetime: u64,
}

pub fn verify_invoice(
    encoded: &str,
    terms: InvoiceTerms<'_>,
) -> Result<VerifiedInvoice, InvoiceError> {
    if encoded.is_empty() || encoded.len() > 8192 {
        return Err(InvoiceError::Encoding);
    }
    let invoice: Bolt11Invoice = encoded.parse().map_err(|_| InvoiceError::Encoding)?;
    let expected_hash: [u8; 32] = Sha256::digest(terms.description).into();
    if terms.amount_msat == 0
        || invoice.amount_milli_satoshis() != Some(terms.amount_msat)
        || invoice.currency() != terms.currency
        || invoice.get_payee_pub_key().serialize() != terms.mint_invoice_key.serialize()
        || !matches!(invoice.description(), Bolt11InvoiceDescriptionRef::Hash(hash) if hash.0.to_byte_array() == expected_hash)
    {
        return Err(InvoiceError::Terms);
    }
    let expires = invoice.expires_at().ok_or(InvoiceError::Expiry)?.as_secs();
    if invoice.duration_since_epoch().as_secs() > terms.current_time.saturating_add(15)
        || invoice.expiry_time() > Duration::from_secs(terms.maximum_lifetime)
        || expires <= terms.current_time
    {
        return Err(InvoiceError::Expiry);
    }
    Ok(VerifiedInvoice {
        payment_hash: invoice.payment_hash().to_byte_array(),
        expires_at: expires,
    })
}
