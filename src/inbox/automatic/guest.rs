//! Guest automatic access is a strict subset of signed manual recovery.
//! It requires an independent seal made at original payment admission.
//! Do not infer it from a paid row, a current alias or a journal restore.

use super::{Automatic, InboxError, Page, ProofStatus, Uuid, Value};

#[derive(sqlx::FromRow)]
struct Admission {
    operation: Uuid,
    guest_admitted_us: i64,
    route_version: i64,
    amount_msat: i64,
    guest_auto_nonce: Vec<u8>,
    guest_auto_seal: Vec<u8>,
}

enum Selection {
    Page(Option<Uuid>),
    Exact(Uuid),
}

impl<S: ProofStatus + Send + Sync + 'static> Automatic<S> {
    // Include the cursor in the same snapshot and authenticate it before
    // returning any IDs. An unrelated, expired or rotated cursor is empty.
    async fn guest_operations(&self, selection: Selection) -> Result<Vec<Uuid>, InboxError> {
        let guest = self.inbox.guest.as_ref().ok_or(InboxError::SessionAuth)?;
        let since = guest.automatic_since.ok_or(InboxError::SessionAuth)?;
        let (cursor, exact) = match selection {
            Selection::Page(before) => (before, None),
            Selection::Exact(operation) => (None, Some(operation)),
        };
        let rows = sqlx::query_as::<_, Admission>(
            "SELECT g.operation, g.guest_admitted_us, g.route_version, g.amount_msat,
                    g.guest_auto_nonce, g.guest_auto_seal
             FROM guest_automatic_inbox g
             JOIN personal_publication_input i ON i.operation=g.operation AND i.kind='private_delivery'
             WHERE g.domain=$1 AND g.owner=$2 AND g.name=$3
               AND g.guest_since=$4 AND g.guest_auto_since=$5
               AND ($6::uuid IS NULL OR (g.created_at, g.operation) <= (
                 SELECT c.created_at, c.operation FROM guest_automatic_inbox c
                 WHERE c.operation=$6 AND c.domain=$1 AND c.owner=$2 AND c.name=$3
                   AND c.guest_since=$4 AND c.guest_auto_since=$5))
               AND ($7::uuid IS NULL OR g.operation=$7)
             ORDER BY g.created_at DESC, g.operation DESC LIMIT $8",
        )
        .bind(&self.inbox.domain)
        .bind(guest.owner.to_byte_array().as_slice())
        .bind(&guest.alias)
        .bind(guest.since)
        .bind(since)
        .bind(cursor)
        .bind(exact)
        .bind(if cursor.is_some() { 52_i64 } else { 51_i64 })
        .fetch_all(&self.inbox.db)
        .await
        .map_err(|_| InboxError::Unavailable)?;
        if let Some(before) = cursor
            && rows.first().map(|row| row.operation) != Some(before)
        {
            return Ok(Vec::new());
        }
        let mut operations = Vec::with_capacity(rows.len());
        for row in rows {
            let aad = guest
                .automatic_aad(
                    &self.inbox.domain,
                    row.guest_admitted_us,
                    row.route_version,
                    row.amount_msat,
                )
                .ok_or(InboxError::Unavailable)?;
            self.inbox
                .key
                .open::<()>(
                    &aad,
                    row.operation,
                    row.guest_auto_seal,
                    row.guest_auto_nonce,
                )
                .map_err(|_| InboxError::Unavailable)?;
            if Some(row.operation) != cursor {
                operations.push(row.operation);
            }
        }
        Ok(operations)
    }

    pub(super) async fn guest_poll(
        &self,
        page: Page,
    ) -> Result<(Vec<Uuid>, Option<Uuid>), InboxError> {
        let mut operations = self.guest_operations(Selection::Page(page.before)).await?;
        let next = if operations.len() > 50 {
            operations.truncate(50);
            operations.last().copied()
        } else {
            None
        };
        Ok((operations, next))
    }

    async fn require_guest(&self, operation: Uuid) -> Result<(), InboxError> {
        if self.guest_operations(Selection::Exact(operation)).await? != [operation] {
            return Err(InboxError::Missing);
        }
        Ok(())
    }

    pub(super) async fn guest_export(
        &self,
        operation: Uuid,
        retained: bool,
    ) -> Result<Value, InboxError> {
        self.require_guest(operation).await?;
        let guest = self.inbox.guest.as_ref().ok_or(InboxError::SessionAuth)?;
        // Keep every existing manual envelope, full-set and NUT-07 check.
        let response = self
            .inbox
            .export(guest.owner.to_byte_array(), operation, retained)
            .await?;
        // Suspension, rotation or recovery while awaiting mint status must
        // suppress the response, leaving manual recovery intact.
        self.require_guest(operation).await?;
        Ok(response)
    }
}
