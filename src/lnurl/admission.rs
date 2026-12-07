//! Local circuit breaker for creation of new invoices. Settlement bypasses it.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use crate::{
    payment::PaymentError,
    quote::{ProviderError, QuoteError},
};

const FAILURE_LIMIT: u8 = 3;
const COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct InvoiceBreaker {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    generation: u64,
    phase: Phase,
}

enum Phase {
    Closed { failures: u8 },
    Open { retry_at: Instant },
    Probing,
}

impl Default for Phase {
    fn default() -> Self {
        Self::Closed { failures: 0 }
    }
}

impl State {
    fn open(&mut self, retry_at: Instant) {
        self.phase = Phase::Open { retry_at };
        // Requests admitted before this cooldown cannot change its outcome.
        self.generation += 1;
    }
}

impl InvoiceBreaker {
    pub(super) fn blocks_admission(&self, now: Instant) -> bool {
        match self.state.lock().unwrap().phase {
            Phase::Closed { .. } => false,
            Phase::Open { retry_at } => now < retry_at,
            Phase::Probing => true,
        }
    }

    pub(super) fn begin(&self, now: Instant) -> Option<Attempt<'_>> {
        let mut state = self.state.lock().unwrap();
        let probe = match state.phase {
            Phase::Closed { .. } => false,
            Phase::Open { retry_at } if now >= retry_at => {
                state.phase = Phase::Probing;
                true
            }
            Phase::Open { .. } | Phase::Probing => return None,
        };
        Some(Attempt {
            breaker: self,
            generation: state.generation,
            probe,
        })
    }
}

pub(super) struct Attempt<'a> {
    breaker: &'a InvoiceBreaker,
    generation: u64,
    probe: bool,
}

impl Attempt<'_> {
    pub(super) fn complete(self, result: &Result<String, QuoteError>, now: Instant) {
        let mut state = self.breaker.state.lock().unwrap();
        if self.generation != state.generation {
            return;
        }
        let dependency_failure = matches!(
            result,
            Err(QuoteError::Provider(
                ProviderError::Unavailable
                    | ProviderError::Malformed
                    | ProviderError::Configuration
            ) | QuoteError::Payment(PaymentError::Storage))
        );
        match &mut state.phase {
            Phase::Closed { failures } if dependency_failure => {
                *failures += 1;
                if *failures >= FAILURE_LIMIT {
                    state.open(now + COOLDOWN);
                }
            }
            Phase::Closed { failures } if result.is_ok() => *failures = 0,
            Phase::Probing if result.is_ok() => state.phase = Phase::default(),
            Phase::Probing if dependency_failure => state.open(now + COOLDOWN),
            Phase::Probing => state.open(now),
            _ => {}
        }
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if self.probe {
            let mut state = self.breaker.state.lock().unwrap();
            if self.generation == state.generation && matches!(state.phase, Phase::Probing) {
                state.open(Instant::now() + COOLDOWN);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trips_and_admits_one_probe_without_using_results_from_the_previous_generation() {
        let breaker = InvoiceBreaker::default();
        let now = Instant::now();
        let failed = Err(QuoteError::Provider(ProviderError::Unavailable));
        let ok = Ok("fixture invoice".to_owned());
        let stale = breaker.begin(now).unwrap();
        for _ in 0..FAILURE_LIMIT - 1 {
            breaker.begin(now).unwrap().complete(&failed, now);
            assert!(!breaker.blocks_admission(now));
        }
        breaker.begin(now).unwrap().complete(&failed, now);
        assert!(breaker.blocks_admission(now));
        stale.complete(&ok, now);
        assert!(breaker.begin(now).is_none());

        let retry = now + COOLDOWN;
        assert!(!breaker.blocks_admission(retry));
        let probe = breaker.begin(retry).unwrap();
        assert!(breaker.blocks_admission(retry));
        assert!(breaker.begin(retry).is_none());
        probe.complete(&failed, retry);
        assert!(breaker.begin(retry).is_none());
        let retry = retry + COOLDOWN;
        drop(breaker.begin(retry).unwrap());
        assert!(breaker.begin(now).is_none());
        let retry = Instant::now() + COOLDOWN;
        breaker.begin(retry).unwrap().complete(&ok, retry);
        assert!(!breaker.blocks_admission(retry));
    }

    #[test]
    fn successful_invoice_resets_failures_and_payment_conflicts_do_not_trip_the_breaker() {
        let breaker = InvoiceBreaker::default();
        let now = Instant::now();
        let failed = Err(QuoteError::Payment(PaymentError::Storage));
        let conflict = Err(QuoteError::Payment(PaymentError::Conflict));
        for _ in 0..FAILURE_LIMIT {
            breaker.begin(now).unwrap().complete(&conflict, now);
        }
        for _ in 0..FAILURE_LIMIT - 1 {
            breaker.begin(now).unwrap().complete(&failed, now);
        }
        breaker
            .begin(now)
            .unwrap()
            .complete(&Ok("fixture invoice".into()), now);
        breaker.begin(now).unwrap().complete(&failed, now);
        assert!(!breaker.blocks_admission(now));
    }
}
