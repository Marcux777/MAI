//! Tempo ativo de leitura. A interface fornece instantes monotônicos.
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct SessionTimer {
    accumulated: Duration,
    since: Option<Instant>,
}

impl SessionTimer {
    pub fn running(&self) -> bool {
        self.since.is_some()
    }

    pub fn resume(&mut self, now: Instant) {
        self.since.get_or_insert(now);
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.accumulated
            + self
                .since
                .map_or(Duration::ZERO, |start| now.duration_since(start))
    }

    pub fn pause(&mut self, now: Instant) {
        self.accumulated = self.elapsed(now);
        self.since = None;
    }

    pub fn display(&self, now: Instant) -> String {
        let s = self.elapsed(now).as_secs();
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_exclude_idle_time_and_keep_fractional_seconds() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut timer = SessionTimer::default();
        timer.resume(start);
        timer.resume(at(300));
        timer.pause(at(700));
        timer.pause(at(1000));
        assert_eq!(timer.elapsed(at(9000)), Duration::from_millis(700));
        timer.resume(at(10000));
        assert_eq!(timer.display(at(10300)), "00:00:01");
        timer.pause(at(3_670_300));
        assert_eq!(timer.display(at(4_000_000)), "01:01:01");
    }
}
