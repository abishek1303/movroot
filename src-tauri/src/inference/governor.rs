use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(60);
pub(crate) const INITIAL_CONCURRENCY: u8 = 16;
const MAX_CONCURRENCY: u8 = 32;
const MAX_REQUESTS: usize = 3_000;
const MAX_TOKENS: usize = 4_000_000;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Quota {
    pub requests: Option<usize>,
    pub tokens: Option<usize>,
    pub remaining_requests: Option<usize>,
    pub remaining_tokens: Option<usize>,
}

pub(super) struct Recovery {
    live: u8,
    target: u8,
    healthy: u8,
    transient: u8,
    round: u8,
    deadline: Option<Instant>,
    latency: Option<Duration>,
    starts: VecDeque<(Instant, usize)>,
    tokens: usize,
    quota: Quota,
    quota_at: Option<Instant>,
}

impl Default for Recovery {
    fn default() -> Self {
        Self {
            live: 0,
            target: INITIAL_CONCURRENCY,
            healthy: 0,
            transient: 0,
            round: 0,
            deadline: None,
            latency: None,
            starts: VecDeque::new(),
            tokens: 0,
            quota: Quota::default(),
            quota_at: None,
        }
    }
}

impl Recovery {
    fn requests(&self) -> usize {
        self.quota
            .requests
            .unwrap_or(MAX_REQUESTS)
            .clamp(1, MAX_REQUESTS)
    }

    pub(super) fn token_limit(&self) -> usize {
        self.quota.tokens.unwrap_or(MAX_TOKENS).clamp(1, MAX_TOKENS)
    }

    pub fn delay(&self, now: Instant) -> Duration {
        let retry = self
            .deadline
            .and_then(|deadline| deadline.checked_duration_since(now))
            .unwrap_or_default();
        let interval = WINDOW / self.requests() as u32;
        let pace = self
            .starts
            .back()
            .and_then(|(last, _)| (*last + interval).checked_duration_since(now))
            .unwrap_or_default();
        retry.max(pace)
    }

    pub(super) fn delay_for(&self, now: Instant, tokens: usize) -> Duration {
        let mut delay = self.delay(now);
        let expires_in = |at: Instant| (at + WINDOW).saturating_duration_since(now);
        if let Some(at) = self.quota_at
            && (self.quota.remaining_requests == Some(0)
                || self
                    .quota
                    .remaining_tokens
                    .is_some_and(|left| left < tokens))
        {
            delay = delay.max(expires_in(at));
        }
        let request_limit = self.requests();
        if self.starts.len() >= request_limit {
            delay = delay.max(expires_in(self.starts[self.starts.len() - request_limit].0));
        }
        let mut needed = self
            .tokens
            .saturating_add(tokens)
            .saturating_sub(self.token_limit());
        if needed > 0 {
            for &(at, weight) in &self.starts {
                needed = needed.saturating_sub(weight);
                if needed == 0 {
                    delay = delay.max(expires_in(at));
                    break;
                }
            }
        }
        delay
    }

    pub fn claim(&mut self, now: Instant, tokens: usize) -> bool {
        while self
            .starts
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) >= WINDOW)
        {
            self.tokens -= self.starts.pop_front().unwrap().1;
        }
        if self
            .quota_at
            .is_some_and(|at| now.duration_since(at) >= WINDOW)
        {
            self.quota.remaining_requests = None;
            self.quota.remaining_tokens = None;
        }
        let tokens = tokens.max(1);
        if !self.delay(now).is_zero()
            || self.live >= self.target
            || self.starts.len() >= self.requests()
            || self.tokens.saturating_add(tokens) > self.token_limit()
            || self.quota.remaining_requests == Some(0)
            || self
                .quota
                .remaining_tokens
                .is_some_and(|remaining| tokens > remaining)
        {
            return false;
        }
        self.live += 1;
        self.starts.push_back((now, tokens));
        self.tokens += tokens;
        self.quota.remaining_requests = self
            .quota
            .remaining_requests
            .map(|remaining| remaining.saturating_sub(1));
        self.quota.remaining_tokens = self
            .quota
            .remaining_tokens
            .map(|remaining| remaining.saturating_sub(tokens));
        true
    }

    pub fn complete(
        &mut self,
        now: Instant,
        status: Option<u16>,
        transient: bool,
        hint: Option<u32>,
        quota: Quota,
        elapsed: Duration,
    ) -> bool {
        self.live = self.live.saturating_sub(1);
        self.quota.requests = quota.requests.or(self.quota.requests);
        self.quota.tokens = quota.tokens.or(self.quota.tokens);
        if quota.remaining_requests.is_some() || quota.remaining_tokens.is_some() {
            let current = self
                .quota_at
                .is_some_and(|at| now.duration_since(at) < WINDOW);
            // Replies can finish out of order. A reply from an older request cannot refill a live budget.
            fn merge(old: Option<usize>, new: Option<usize>, current: bool) -> Option<usize> {
                match (old, new) {
                    (Some(a), Some(b)) if current => Some(a.min(b)),
                    (_, Some(b)) => Some(b),
                    (old, None) if current => old,
                    _ => None,
                }
            }
            self.quota.remaining_requests = merge(
                self.quota.remaining_requests,
                quota.remaining_requests,
                current,
            );
            self.quota.remaining_tokens =
                merge(self.quota.remaining_tokens, quota.remaining_tokens, current);
            if !current {
                self.quota_at = Some(now);
            }
        }

        if status == Some(429) {
            if self.deadline.is_none_or(|deadline| deadline <= now) {
                self.round = (self.round + 1).min(6);
                self.target = (self.target / 2).max(2);
                self.healthy = 0;
            }
            let jitter = u64::from(uuid::Uuid::new_v4().as_bytes()[0]);
            let backoff = Duration::from_millis(500 * (1 << self.round.saturating_sub(1)) + jitter);
            self.extend(
                now,
                backoff.max(Duration::from_secs(hint.unwrap_or(0).into())),
            );
            return hint.is_some_and(|seconds| seconds > 300);
        }
        if let Some(seconds) = hint {
            self.extend(now, Duration::from_secs(seconds.into()));
        }
        if transient {
            self.healthy = 0;
            self.transient += 1;
            if self.transient >= 3 {
                self.target = (self.target * 3 / 4).max(2);
                self.transient = 0;
            }
        } else if status == Some(200) && self.deadline.is_none_or(|deadline| deadline <= now) {
            self.round = 0;
            self.transient = 0;
            let mean = self
                .latency
                .map_or(elapsed, |previous| previous * 7 / 8 + elapsed / 8);
            self.latency = Some(mean);
            if self.live + 1 >= self.target && elapsed <= mean.saturating_mul(2) {
                self.healthy += 1;
                if self.healthy >= self.target {
                    self.target = (self.target + 1).min(MAX_CONCURRENCY);
                    self.healthy = 0;
                }
            }
        }
        hint.is_some_and(|seconds| seconds > 300)
    }

    fn extend(&mut self, now: Instant, delay: Duration) {
        let deadline = now + delay;
        self.deadline = Some(self.deadline.map_or(deadline, |old| old.max(deadline)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttling_reduces_capacity_and_honors_the_longest_retry_after() {
        let now = Instant::now();
        let mut governor = Recovery::default();
        for index in 0..16 {
            assert!(governor.claim(now + Duration::from_millis(index * 20), 1000));
        }
        let later = now + Duration::from_secs(1);
        assert!(!governor.claim(later, 1000));
        governor.complete(
            later,
            Some(429),
            false,
            Some(45),
            Quota::default(),
            Duration::from_secs(1),
        );
        governor.complete(
            later,
            Some(429),
            false,
            Some(1),
            Quota::default(),
            Duration::from_secs(1),
        );
        assert_eq!(governor.target, 8);
        assert_eq!(governor.delay(later), Duration::from_secs(45));
        assert!(!governor.claim(later + Duration::from_secs(45), 1000));
        for _ in 0..8 {
            governor.complete(
                later,
                Some(200),
                false,
                None,
                Quota::default(),
                Duration::from_secs(1),
            );
        }
        assert!(governor.claim(later + Duration::from_secs(45), 1000));
    }

    #[test]
    fn grows_capacity_gradually_after_cooldown() {
        let now = Instant::now();
        let mut governor = Recovery::default();
        assert!(governor.claim(now, 1000));
        governor.complete(now, Some(429), false, Some(2), Quota::default(), WINDOW);
        assert!(!governor.claim(now + Duration::from_millis(1999), 1000));
        let resumed = now + Duration::from_secs(2);
        for index in 0..8 {
            assert!(governor.claim(resumed + Duration::from_millis(index * 20), 1000));
        }
        for index in 0..8 {
            let at = resumed + Duration::from_secs(1) + Duration::from_millis(index * 20);
            governor.complete(
                at,
                Some(200),
                false,
                None,
                Quota::default(),
                Duration::from_secs(1),
            );
            assert!(governor.claim(at, 1000));
        }
        assert_eq!(governor.target, 9);
    }

    #[test]
    fn published_quota_limits_requests_and_tokens() {
        let now = Instant::now();
        let mut governor = Recovery::default();
        assert!(governor.claim(now, 4000));
        governor.complete(
            now,
            Some(200),
            false,
            None,
            Quota {
                requests: Some(60),
                remaining_tokens: Some(900),
                ..Quota::default()
            },
            Duration::from_millis(100),
        );
        assert!(!governor.claim(now + Duration::from_millis(200), 800));
        assert!(!governor.claim(now + Duration::from_secs(1), 1000));
        assert_eq!(
            governor.delay_for(now + Duration::from_secs(1), 1000),
            Duration::from_secs(59)
        );
        assert!(governor.claim(now + Duration::from_secs(1), 800));
        assert!(governor.claim(now + Duration::from_secs(61), 800));
    }

    #[test]
    fn waits_until_enough_local_token_capacity_expires() {
        let now = Instant::now();
        let mut governor = Recovery::default();
        governor.quota.tokens = Some(100);
        assert!(governor.claim(now, 30));
        assert!(governor.claim(now + Duration::from_secs(1), 60));
        let blocked_at = now + Duration::from_secs(2);
        assert!(!governor.claim(blocked_at, 50));
        assert_eq!(governor.delay_for(blocked_at, 50), Duration::from_secs(59));
        assert!(governor.claim(now + Duration::from_secs(61), 50));
    }

    #[test]
    fn reports_controlled_transport_throughput() {
        // Feed the governor a fixed transport latency and polling interval so
        // host timer granularity cannot change the peak being measured.
        let latency = Duration::from_millis(750);
        for capacity in [4, 8, 16, 32] {
            let mut policy = Recovery {
                target: capacity,
                ..Recovery::default()
            };
            let start = Instant::now();
            let mut replies = VecDeque::new();
            let mut sent = 0;
            let mut peak = 0;
            for milliseconds in (0..60_000).step_by(5) {
                let now = start + Duration::from_millis(milliseconds);
                while replies.front().is_some_and(|reply| *reply <= now) {
                    replies.pop_front();
                    policy.complete(now, Some(200), false, None, Quota::default(), latency);
                    policy.target = capacity;
                }
                if sent == 64 && replies.is_empty() {
                    eprintln!(
                        "controlled transport: concurrency={capacity}; requests={sent}; peak={peak}; rps={:.2}",
                        64.0 / now.duration_since(start).as_secs_f64()
                    );
                    break;
                }
                if sent < 64 && policy.claim(now, 1000) {
                    sent += 1;
                    peak = peak.max(policy.live);
                    replies.push_back(now + latency);
                }
            }
            assert_eq!(sent, 64);
            assert!(replies.is_empty());
            assert_eq!(peak, capacity);
        }
    }
}
