use super::{Result, Store, now, runs::Usage};
use rusqlite::{Transaction, params};
use uuid::Uuid;

impl Store {
    pub(crate) async fn mark_possible_send(&self, attempt: Uuid) -> Result<bool> {
        self.write(move |transaction| {
            Ok(transaction.execute(
                "UPDATE inference_attempts SET transport_state = 'possibleSend', dispatched_at = ?2
                 WHERE id = ?1 AND transport_state = 'reserved'
                   AND EXISTS (
                       SELECT 1 FROM inference_attempt_context owner
                       WHERE owner.attempt_id = inference_attempts.id
                         AND owner.owner_state = 'claimed' AND owner.run_state = 'running'
                   )",
                params![attempt.to_string(), now()],
            )? == 1)
        })
        .await
    }
}

pub(super) fn settle_attempt(
    transaction: &Transaction<'_>,
    attempt: &str,
    at: i64,
    sent: bool,
    failure: Option<&'static str>,
    usage: Option<&Usage>,
) -> Result<bool> {
    let transport = if !sent {
        "notSent"
    } else if matches!(failure, Some("cancelled" | "network" | "timeout")) && usage.is_none() {
        "interrupted"
    } else if failure.is_some() {
        "failed"
    } else {
        "reply"
    };
    let accounting = if !sent {
        "released"
    } else if usage.is_some() {
        "reconciled"
    } else {
        "outstanding"
    };
    transaction.execute(
        "UPDATE inference_attempts SET transport_state = ?2, accounting_state = ?3,
            failure_code = ?4, settled_at = ?5, dispatched_at = CASE WHEN ?6 THEN COALESCE(dispatched_at, ?5) END,
            input_tokens = ?7, output_tokens = ?8, cached_input_tokens = ?9,
            reasoning_tokens = ?10, estimated_nanos = ?11, upper_estimate = ?12
         WHERE id = ?1 AND (transport_state = 'possibleSend'
             OR (NOT ?6 AND transport_state = 'reserved'))",
        params![
            attempt,
            transport,
            accounting,
            failure,
            at,
            sent,
            usage.as_ref().map(|u| u.input),
            usage.as_ref().map(|u| u.output),
            usage.as_ref().and_then(|u| u.cached),
            usage.as_ref().and_then(|u| u.reasoning),
            usage.as_ref().map(|u| u.cost),
            usage.is_some_and(|u| u.upper_estimate)
        ],
    ).map(|count| count == 1).map_err(Into::into)
}
