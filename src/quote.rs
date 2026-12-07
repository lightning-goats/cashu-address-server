//! Persistent quote orchestration shared by the claimant's IPC and worker.

use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::{StreamExt, stream};
use lightning_invoice::Currency;
use secp256k1::PublicKey;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    issuance::{BlindedOutput, Keyset},
    payment::{
        JournalRecord, MintInvoicePolicy, PaymentError, PaymentIntent, PaymentJobKind,
        PaymentLease, PaymentStore, PendingQuote, PollQueue, PreparedPayment,
    },
    provider::{
        ClaimReply, ClaimRequest, QuoteReply, QuoteRequest, RecoveryQuoteReply, StatusReply,
    },
};

#[derive(Debug, PartialEq, Eq)]
pub enum ProviderError {
    Configuration,
    Unavailable,
    Conflict,
    Malformed,
}

pub trait Mint {
    fn keyset(
        &self,
        id: Option<&str>,
    ) -> impl Future<Output = Result<Keyset, ProviderError>> + Send;
    fn create(
        &self,
        input: &QuoteRequest,
    ) -> impl Future<Output = Result<QuoteReply, ProviderError>> + Send;
    fn status(
        &self,
        operation: Uuid,
    ) -> impl Future<Output = Result<StatusReply, ProviderError>> + Send;
    fn lookup_recovery(
        &self,
        _operation: Uuid,
    ) -> impl Future<Output = Result<RecoveryQuoteReply, ProviderError>> + Send {
        std::future::ready(Err(ProviderError::Unavailable))
    }
    fn restore(
        &self,
        operation: Uuid,
        outputs: &[BlindedOutput],
    ) -> impl Future<Output = Result<ClaimReply, ProviderError>> + Send;
    fn issue(
        &self,
        operation: Uuid,
        input: &ClaimRequest<'_>,
    ) -> impl Future<Output = Result<ClaimReply, ProviderError>> + Send;
}

pub trait RecoveryJournal {
    fn persist(
        &self,
        input: &JournalRecord,
    ) -> impl Future<Output = Result<[u8; 32], ProviderError>> + Send;
}

#[derive(Debug, PartialEq, Eq)]
pub enum QuoteError {
    Provider(ProviderError),
    Payment(PaymentError),
}

impl From<ProviderError> for QuoteError {
    fn from(value: ProviderError) -> Self {
        Self::Provider(value)
    }
}

impl From<PaymentError> for QuoteError {
    fn from(value: PaymentError) -> Self {
        Self::Payment(value)
    }
}

pub struct QuoteService<M, J> {
    store: PaymentStore,
    mint: M,
    journal: J,
    currency: Currency,
    signer: PublicKey,
    max_lifetime: u64,
}

impl<M: Mint, J: RecoveryJournal> QuoteService<M, J> {
    pub async fn database_available(&self) -> bool {
        self.store.database_available().await
    }

    pub async fn mint_keyset_available(&self) -> bool {
        self.mint.keyset(None).await.is_ok()
    }

    pub fn new(
        store: PaymentStore,
        mint: M,
        journal: J,
        currency: Currency,
        signer: PublicKey,
        max_lifetime: u64,
    ) -> Self {
        Self {
            store,
            mint,
            journal,
            currency,
            signer,
            max_lifetime,
        }
    }

    pub async fn existing_invoice(
        &self,
        intent: &PaymentIntent<'_>,
        now: u64,
    ) -> Result<Option<String>, QuoteError> {
        Ok(self.store.prior_invoice(intent, now).await?)
    }

    pub async fn recipient(&self, name: &str) -> Result<secp256k1::XOnlyPublicKey, QuoteError> {
        Ok(self.store.recipient(name).await?)
    }

    pub async fn invoice(&self, intent: PaymentIntent<'_>, now: u64) -> Result<String, QuoteError> {
        let keyset = self.mint.keyset(None).await?;
        let mut payment = self.store.prepare(intent, &keyset).await?;
        if payment.claim_plan().is_err() {
            let digest = self.journal.persist(payment.journal_record()).await?;
            self.store.confirm_journal(&mut payment, digest).await?;
        }
        let input = frozen_quote(&payment)?;
        let response = self.mint.create(&input).await?;
        check_quote_binding(&input, &response)?;
        let invoice: lightning_invoice::Bolt11Invoice = response
            .request
            .parse()
            .map_err(|_| ProviderError::Malformed)?;
        if response.payment_hash != invoice.payment_hash().to_string() {
            return Err(ProviderError::Malformed.into());
        }
        self.store
            .record_invoice(
                &payment,
                &response.quote,
                &response.request,
                MintInvoicePolicy {
                    signer: self.signer,
                    currency: self.currency.clone(),
                    now,
                    max_lifetime: self.max_lifetime,
                },
            )
            .await?;
        Ok(response.request)
    }

    /// Continue rotating due quotes when an individual upstream lookup fails.
    pub async fn poll(&self, limit: i64) -> Result<(usize, usize), QuoteError> {
        let mut quotes = self.store.due_quotes(PollQueue::Current, limit).await?;
        let remaining = limit - quotes.len() as i64;
        if remaining > 0 {
            quotes.extend(self.store.due_quotes(PollQueue::Expired, remaining).await?);
        }
        self.poll_quotes(quotes, 1).await
    }

    pub async fn poll_queue(
        &self,
        queue: PollQueue,
        limit: i64,
    ) -> Result<(usize, usize), QuoteError> {
        let quotes = self.store.due_quotes(queue, limit).await?;
        let parallel = match queue {
            PollQueue::Current => 4,
            PollQueue::Expired => 1,
        };
        self.poll_quotes(quotes, parallel).await
    }

    async fn poll_quotes(
        &self,
        quotes: Vec<PendingQuote>,
        parallel: usize,
    ) -> Result<(usize, usize), QuoteError> {
        let mut settled = 0;
        let mut failures = 0;
        let latest = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(now) => now.as_secs().saturating_add(15),
            Err(_) => return Err(ProviderError::Unavailable.into()),
        };
        let mut replies = stream::iter(quotes)
            .map(|quote| async { (self.mint.status(quote.operation).await, quote) })
            .buffer_unordered(parallel);
        while let Some((reply, quote)) = replies.next().await {
            match reply {
                Ok(reply)
                    if reply.operation == quote.operation
                        && reply.quote == quote.quote
                        && reply.payment_hash == hex::encode(quote.payment_hash)
                        && reply.settled == reply.settled_at.is_some()
                        && reply
                            .settled_at
                            .is_none_or(|time| (1..=latest).contains(&time)) =>
                {
                    if let Some(time) = reply.settled_at {
                        self.store
                            .record_paid_at(
                                quote.operation,
                                &quote.quote,
                                quote.payment_hash,
                                Some(time as i64),
                            )
                            .await?;
                        settled += 1;
                    }
                }
                _ => failures += 1,
            }
        }
        Ok((settled, failures))
    }

    pub async fn issue_one(&self) -> Result<bool, QuoteError> {
        let Some(lease) = self.store.lease(PaymentJobKind::Issue).await? else {
            return Ok(false);
        };
        let result = self.issue_leased(&lease).await;
        if result.is_err() {
            let delay =
                2_i32.pow(lease.attempts().min(8) as u32) + (rand::random::<u8>() % 8) as i32;
            self.store.defer(&lease, delay).await?;
        }
        result.map(|()| true)
    }

    pub async fn reconcile_receipt(&self) -> Result<Option<bool>, QuoteError> {
        Ok(self.store.reconcile_receipt().await?)
    }

    async fn issue_leased(&self, lease: &PaymentLease) -> Result<(), QuoteError> {
        let payment = self.store.load_leased_payment(lease).await?;
        let plan = payment.claim_plan()?;
        let operation = payment.operation();
        let outputs: Vec<_> = plan.outputs().cloned().collect();
        let key_id = &outputs.first().ok_or(ProviderError::Malformed)?.id;
        let keys = self.mint.keyset(Some(key_id)).await?;
        // An accepted request may have lost its HTTP response. Query the
        // original blinded outputs before considering an issuance call.
        let restored = self.mint.restore(operation, &outputs).await?;
        let response = if restored.outputs.is_empty() && restored.signatures.is_empty() {
            if payment.restore_only() {
                return Err(PaymentError::Durability.into());
            }
            let signature = plan
                .sign_quote(&format!("cas-{operation}"))
                .map_err(|_| ProviderError::Malformed)?
                .to_string();
            self.mint
                .issue(
                    operation,
                    &ClaimRequest {
                        outputs: &outputs,
                        signature,
                    },
                )
                .await?
        } else {
            restored
        };
        if response.outputs != outputs || response.signatures.len() != outputs.len() {
            return Err(ProviderError::Malformed.into());
        }
        self.store
            .complete_issuance(lease, &keys, &response.signatures)
            .await?;
        Ok(())
    }
}

/// Import a record from an independent recovery export into a fenced database.
/// This read-only mint lookup cannot create a quote.
pub async fn recover_record(
    store: &PaymentStore,
    mint: &impl Mint,
    record: JournalRecord,
    policy: MintInvoicePolicy,
) -> Result<(), QuoteError> {
    let payment = store.open_recovery_record(record)?;
    let input = frozen_quote(&payment)?;
    let recovered = mint.lookup_recovery(input.operation).await?;
    check_quote_binding(&input, &recovered.quote)?;
    if recovered.issued && recovered.settled_at.is_none() {
        return Err(ProviderError::Malformed.into());
    }
    store
        .import_recovery_invoice(&payment, &recovered, policy)
        .await?;
    Ok(())
}

fn frozen_quote(payment: &PreparedPayment) -> Result<QuoteRequest, QuoteError> {
    let plan = payment.claim_plan()?;
    let outputs: Vec<_> = plan.outputs().cloned().collect();
    let keyset_id = outputs.first().ok_or(ProviderError::Malformed)?.id.clone();
    let claim_pubkey = plan
        .claim_pubkey()
        .map_err(|_| ProviderError::Malformed)?
        .to_string();
    Ok(QuoteRequest {
        operation: payment.operation(),
        amount_sat: payment.amount_msat() / 1000,
        unit: "sat",
        description_hash: hex::encode(payment.description_hash()),
        claim_pubkey,
        keyset_id,
        outputs,
    })
}

fn check_quote_binding(input: &QuoteRequest, reply: &QuoteReply) -> Result<(), ProviderError> {
    if reply.operation != input.operation
        || reply.quote != format!("cas-{}", input.operation)
        || reply.claim_pubkey != input.claim_pubkey
        || reply.commitment != quote_commitment(input)?
    {
        return Err(ProviderError::Malformed);
    }
    Ok(())
}

pub fn quote_commitment(input: &QuoteRequest) -> Result<String, ProviderError> {
    let serialized = serde_json::to_vec(input).map_err(|_| ProviderError::Malformed)?;
    let mut hash = Sha256::new();
    hash.update(b"cas-mint-quote-v1");
    hash.update(&serialized);
    Ok(hex::encode(hash.finalize()))
}
