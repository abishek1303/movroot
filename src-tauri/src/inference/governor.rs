use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Recovery {
    live: u8,
    round: u8,
    probing: bool,
    transient: u8,
    deadline: Option<Instant>,
}

impl Recovery {
    pub fn delay(&self, now: Instant) -> Duration {
        self.deadline
            .and_then(|deadline| deadline.checked_duration_since(now))
            .unwrap_or_default()
    }

    pub fn claim(&mut self, now: Instant) -> bool {
        if !self.delay(now).is_zero() || (self.round != 0 && self.live != 0) {
            return false;
        }
        self.probing = self.round != 0;
        self.live += 1;
        true
    }

    pub fn complete(
        &mut self,
        now: Instant,
        status: Option<u16>,
        transient: bool,
        hint: Option<u32>,
    ) -> bool {
        let probe = std::mem::take(&mut self.probing);
        self.live = self.live.saturating_sub(1);
        if status == Some(429) {
            if self.round == 0 || probe {
                self.round = (self.round + 1).min(3);
            }
            let floor = [30, 60, 120][usize::from(self.round - 1)];
            self.extend(now, hint.unwrap_or(0).max(floor));
            return self.round == 3 || hint.is_some_and(|seconds| seconds > 300);
        }
        if probe && status.is_some() {
            self.round = 0;
        }
        if let Some(seconds) = hint {
            self.extend(now, seconds);
        }
        if probe && status.is_none() {
            self.extend(now, 30);
        }
        self.transient = if transient {
            self.transient.saturating_add(1)
        } else {
            0
        };
        if self.transient >= 5 {
            self.transient = 0;
            self.extend(now, 60);
            return true;
        }
        hint.is_some_and(|seconds| seconds > 300)
    }

    fn extend(&mut self, now: Instant, seconds: u32) {
        let deadline = now + Duration::from_secs(seconds.into());
        self.deadline = Some(self.deadline.map_or(deadline, |old| old.max(deadline)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_429s_share_round_and_only_one_probe_starts() {
        let now = Instant::now();
        let mut governor = Recovery::default();
        assert!(governor.claim(now));
        assert!(governor.claim(now));
        assert!(!governor.complete(now, Some(429), false, Some(45)));
        assert!(!governor.complete(now, Some(429), false, Some(1)));
        assert_eq!(governor.delay(now), Duration::from_secs(45));
        let later = now + Duration::from_secs(45);
        assert!(governor.claim(later));
        assert!(!governor.claim(later));
        assert!(!governor.complete(later, Some(429), false, None));
        assert_eq!(governor.delay(later), Duration::from_secs(60));
        let later = later + Duration::from_secs(60);
        assert!(governor.claim(later));
        assert!(governor.complete(later, Some(429), false, None));
    }
}
