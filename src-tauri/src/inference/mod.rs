pub mod credentials;
pub mod file;
pub(crate) mod governor;
pub(crate) mod responses;
pub(crate) mod search;
pub mod transport;

use serde::Serialize;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use uuid::Uuid;

const DEFAULT_DISPATCH_LIMIT: u8 = 20;
const MINIMUM_START_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub code: &'static str,
    pub http_status: Option<u16>,
    pub retry_after_seconds: Option<u32>,
}

impl Failure {
    pub fn new(code: &'static str) -> Self {
        Self {
            code,
            http_status: None,
            retry_after_seconds: None,
        }
    }
}

#[derive(Default)]
struct Session {
    id: Option<Uuid>,
    active: bool,
    file_run: usize,
    requests: u32,
    cancel_next: bool,
    dispatches: u8,
    cooldown: Option<Instant>,
    last_start: Option<Instant>,
    recovery: governor::Recovery,
    cancellation: Option<(u32, oneshot::Sender<()>)>,
}

#[derive(Clone)]
pub struct State(Arc<Mutex<Session>>, u8);

impl Default for State {
    fn default() -> Self {
        Self::with_limit(DEFAULT_DISPATCH_LIMIT)
    }
}

pub(crate) struct FileLease<'a>(&'a State);

impl Drop for FileLease<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().file_run -= 1;
    }
}

pub struct Lease<'a> {
    state: &'a State,
    id: Uuid,
}

impl State {
    pub fn with_limit(limit: u8) -> Self {
        Self(Arc::new(Mutex::new(Session::default())), limit.clamp(1, 30))
    }

    pub(crate) fn page_session(&self) -> Option<Uuid> {
        self.0.lock().unwrap().id
    }

    pub(crate) fn begin_file_run(&self, id: Uuid) -> Result<FileLease<'_>, Failure> {
        let mut state = self.0.lock().unwrap();
        if state.id != Some(id) {
            return Err(Failure::new("staleSession"));
        }
        if state.active && state.cancellation.is_none() {
            return Err(Failure::new("busy"));
        }
        state.file_run += 1;
        Ok(FileLease(self))
    }

    pub(crate) fn file_send_delay(&self) -> Duration {
        self.file_send_delay_for(0)
    }

    pub(crate) fn file_send_delay_for(&self, tokens: usize) -> Duration {
        let state = self.0.lock().unwrap();
        let now = Instant::now();
        let pace = pacing_delay(state.last_start, now).unwrap_or_default();
        pace.max(state.recovery.delay_for(now, tokens)).max(
            state
                .cooldown
                .and_then(|until| until.checked_duration_since(now))
                .unwrap_or_default(),
        )
    }

    pub(crate) fn claim_file_send(&self, id: Uuid, tokens: usize) -> Result<(), Failure> {
        let mut state = self.0.lock().unwrap();
        if state.id != Some(id) || state.file_run == 0 {
            return Err(Failure::new("staleSession"));
        }
        if tokens > state.recovery.token_limit() {
            return Err(Failure::new("requestLimit"));
        }
        if state
            .cooldown
            .is_some_and(|deadline| deadline > Instant::now())
        {
            return Err(Failure::new("rateLimited"));
        }
        if pacing_delay(state.last_start, Instant::now()).is_some() {
            return Err(Failure::new("busy"));
        }
        if !state.recovery.claim(Instant::now(), tokens) {
            return Err(Failure::new("busy"));
        }
        state.last_start = Some(Instant::now());
        Ok(())
    }

    pub(crate) fn finish_file_send(
        &self,
        status: Option<u16>,
        code: Option<&str>,
        hint: Option<u32>,
        quota: governor::Quota,
        elapsed: Duration,
    ) -> bool {
        let transient = matches!(code, Some("network" | "timeout" | "providerUnavailable"));
        self.0.lock().unwrap().recovery.complete(
            Instant::now(),
            status,
            transient,
            hint,
            quota,
            elapsed,
        )
    }

    pub fn matches_session(&self, id: Uuid) -> bool {
        self.0.lock().unwrap().id == Some(id)
    }

    #[cfg(test)]
    fn observe_failure(&self, failure: &Failure) {
        if failure.code == "rateLimited" {
            let seconds = failure.retry_after_seconds.unwrap_or(30).max(30);
            let deadline = Instant::now() + Duration::from_secs(seconds.into());
            let mut session = self.0.lock().unwrap();
            session.cooldown = Some(
                session
                    .cooldown
                    .map_or(deadline, |active| active.max(deadline)),
            );
        }
    }

    pub fn page_loading(&self) {
        let mut session = self.0.lock().unwrap();
        session.id = None;
        if let Some((_, cancel)) = session.cancellation.take() {
            let _ = cancel.send(());
        }
    }

    pub fn page_ready(&self) {
        let mut session = self.0.lock().unwrap();
        if session.id.is_none() {
            session.id = Some(Uuid::new_v4());
            session.requests = 0;
            session.cancel_next = false;
        }
    }

    pub fn credential(&self, expected: Option<Uuid>) -> Result<Lease<'_>, Failure> {
        let mut session = self.0.lock().unwrap();
        let id = session
            .id
            .filter(|id| expected.is_none_or(|expected| expected == *id))
            .ok_or_else(|| Failure::new("staleSession"))?;
        if session.active || (expected.is_some() && session.file_run != 0) {
            return Err(Failure::new("busy"));
        }
        session.active = true;
        Ok(Lease { state: self, id })
    }

    #[cfg(any(dev, test))]
    pub fn begin(
        &self,
        id: Uuid,
        request: u32,
    ) -> Result<(Lease<'_>, oneshot::Receiver<()>), Failure> {
        self.begin_request(id, request, true)
    }
    pub(crate) fn begin_search(
        &self,
        id: Uuid,
        request: u32,
    ) -> Result<(Lease<'_>, oneshot::Receiver<()>), Failure> {
        self.begin_request(id, request, false)
    }
    fn begin_request(
        &self,
        id: Uuid,
        request: u32,
        diagnostic: bool,
    ) -> Result<(Lease<'_>, oneshot::Receiver<()>), Failure> {
        let mut session = self.0.lock().unwrap();
        if session.id != Some(id) {
            return Err(Failure::new("staleSession"));
        }
        if session.requests.checked_add(1) != Some(request) {
            return Err(Failure::new("invalidRequest"));
        }
        session.requests = request;
        if std::mem::take(&mut session.cancel_next) {
            return Err(Failure::new("cancelled"));
        }
        if session.active || (diagnostic && session.file_run != 0) {
            return Err(Failure::new("busy"));
        }
        if diagnostic && session.dispatches >= self.1 {
            return Err(Failure::new("budgetExceeded"));
        }
        let (send, receive) = oneshot::channel();
        session.active = true;
        session.cancellation = Some((request, send));
        Ok((Lease { state: self, id }, receive))
    }

    pub fn cancel(&self, id: Uuid, request: u32) {
        let mut session = self.0.lock().unwrap();
        if session.id != Some(id) {
            return;
        }
        if session
            .cancellation
            .as_ref()
            .is_some_and(|(active, _)| *active == request)
        {
            if let Some((_, send)) = session.cancellation.take() {
                let _ = send.send(());
            }
        } else if session.requests.checked_add(1) == Some(request) {
            session.cancel_next = true;
        }
    }
}

fn pacing_delay(last_start: Option<Instant>, now: Instant) -> Option<Duration> {
    last_start
        .and_then(|start| start.checked_add(MINIMUM_START_INTERVAL))
        .and_then(|ready| ready.checked_duration_since(now))
        .filter(|delay| !delay.is_zero())
}

impl Lease<'_> {
    pub fn session_id(&self) -> Uuid {
        self.id
    }

    pub fn remaining(&self) -> Result<u8, Failure> {
        let session = self.state.0.lock().unwrap();
        if session.id != Some(self.id) {
            return Err(Failure::new("staleSession"));
        }
        Ok(self.state.1 - session.dispatches)
    }

    pub async fn wait_for_pacing(&self) {
        let last_start = self.state.0.lock().unwrap().last_start;
        if let Some(delay) = pacing_delay(last_start, Instant::now()) {
            tokio::time::sleep(delay).await;
        }
    }

    #[cfg(any(dev, test))]
    pub fn dispatch(&self) -> Result<(), Failure> {
        self.dispatch_inner(true, 2048)
    }

    pub(crate) fn dispatch_search(&self, tokens: usize) -> Result<(), Failure> {
        self.dispatch_inner(false, tokens)
    }

    fn dispatch_inner(&self, diagnostic: bool, tokens: usize) -> Result<(), Failure> {
        let mut session = self.state.0.lock().unwrap();
        if session.id != Some(self.id) || session.cancellation.is_none() {
            return Err(Failure::new("cancelled"));
        }
        if diagnostic && session.dispatches >= self.state.1 {
            return Err(Failure::new("budgetExceeded"));
        }
        let recovery_delay = session.recovery.delay(Instant::now());
        if !recovery_delay.is_zero() {
            let mut failure = Failure::new("rateLimited");
            failure.retry_after_seconds = u32::try_from(recovery_delay.as_secs()).ok();
            return Err(failure);
        }
        if let Some(remaining) = session
            .cooldown
            .and_then(|until| until.checked_duration_since(Instant::now()))
        {
            let mut failure = Failure::new("rateLimited");
            failure.retry_after_seconds = Some((remaining.as_secs() as u32 + 1).min(3600));
            return Err(failure);
        }
        if !session.recovery.claim(Instant::now(), tokens) {
            return Err(Failure::new("rateLimited"));
        }
        if diagnostic {
            session.dispatches += 1;
        }
        session.last_start = Some(Instant::now());
        Ok(())
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut session = self.state.0.lock().unwrap();
        session.active = false;
        session.cancellation = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pacing_uses_the_last_admission_and_does_not_accumulate_a_burst() {
        let start = Instant::now();
        assert_eq!(pacing_delay(None, start), None);
        assert_eq!(
            pacing_delay(Some(start), start + Duration::from_millis(12)),
            Some(Duration::from_millis(8))
        );
        let idle = start + Duration::from_secs(30);
        assert_eq!(pacing_delay(Some(start), idle), None);
        assert_eq!(pacing_delay(Some(idle), idle), Some(MINIMUM_START_INTERVAL));
    }

    #[test]
    fn a_shorter_rate_limit_reply_cannot_shorten_existing_cooldown() {
        let state = State::default();
        let mut failure = Failure::new("rateLimited");
        failure.retry_after_seconds = Some(120);
        state.observe_failure(&failure);
        let deadline = state.0.lock().unwrap().cooldown;
        failure.retry_after_seconds = Some(1);
        state.observe_failure(&failure);
        assert_eq!(state.0.lock().unwrap().cooldown, deadline);
    }

    #[test]
    fn reload_cancels_pending_inference_and_preserves_serialization() {
        let state = State::default();
        state.page_ready();
        let id = state.credential(None).unwrap().session_id();
        let (lease, mut cancel) = state.begin(id, 1).unwrap();
        state.page_loading();
        state.page_ready();
        assert_eq!(cancel.try_recv(), Ok(()));
        assert!(lease.dispatch().is_err());
        assert!(state.credential(None).is_err());
        drop(lease);

        let current = state.credential(None).unwrap();
        assert_ne!(current.session_id(), id);
        assert_eq!(current.remaining().unwrap(), DEFAULT_DISPATCH_LIMIT);
        assert!(state.credential(Some(id)).is_err());
    }

    #[test]
    fn cooldown_survives_reload_without_charging_local_rejections() {
        let state = State::default();
        state.page_ready();
        let mut failure = Failure::new("rateLimited");
        failure.retry_after_seconds = Some(120);
        state.observe_failure(&failure);
        state.page_loading();
        state.page_ready();
        let id = state.credential(None).unwrap().session_id();
        let (lease, _cancel) = state.begin(id, 1).unwrap();
        assert_eq!(lease.dispatch().unwrap_err().code, "rateLimited");
        assert_eq!(lease.remaining().unwrap(), DEFAULT_DISPATCH_LIMIT);
    }

    #[test]
    fn caps_dispatched_work_across_reload_and_rejects_replays() {
        let state = State::default();
        state.page_ready();
        let id = state.credential(None).unwrap().session_id();
        state.cancel(id, 1);
        assert!(matches!(
            state.begin(id, 1),
            Err(Failure {
                code: "cancelled",
                ..
            })
        ));
        assert!(matches!(
            state.begin(id, 1),
            Err(Failure {
                code: "invalidRequest",
                ..
            })
        ));
        for request in 2..=u32::from(DEFAULT_DISPATCH_LIMIT) + 1 {
            let (work, _cancel) = state.begin(id, request).unwrap();
            assert!(state.credential(Some(id)).is_err());
            std::thread::sleep(state.file_send_delay());
            work.dispatch().unwrap();
            state.finish_file_send(
                Some(200),
                None,
                None,
                Default::default(),
                Duration::from_millis(5),
            );
        }
        state.page_loading();
        state.page_ready();
        let fresh = state.credential(None).unwrap().session_id();
        assert_ne!(fresh, id);
        assert!(matches!(
            state.begin(fresh, 1),
            Err(Failure {
                code: "budgetExceeded",
                ..
            })
        ));
    }
}

pub(crate) fn benchmark_enabled() -> bool {
    static ENABLED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var("MOVROOT_BENCHMARK").as_deref() == Ok("1"));
    *ENABLED
}

pub(crate) fn benchmark_event(
    workflow: &str,
    attempt: uuid::Uuid,
    event: &str,
    fields: serde_json::Value,
) {
    if benchmark_enabled() {
        use std::io::Write;
        let _ = writeln!(
            std::io::stderr().lock(),
            "movroot-benchmark {}",
            serde_json::json!({
                "workflow": workflow, "attempt": attempt, "event": event,
                "atMs": crate::persistence::now(), "fields": fields
            })
        );
    }
}
