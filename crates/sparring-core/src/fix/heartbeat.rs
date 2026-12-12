//! The session's timers: sparring's heartbeats and the watch for a silent
//! client. The factors are QuickFIX's (`SessionState.h`): a TestRequest after
//! 1.2 × HeartBtInt without a message from the client, a timeout after 2.4 ×.

use std::time::Duration;

use tokio::time::Instant;

/// 1.2 × and 2.4 × the interval, as exact fractions: `mul_f64` rounds.
fn test_request_after(interval: Duration) -> Duration {
    interval * 6 / 5
}

fn timeout_after(interval: Duration) -> Duration {
    interval * 12 / 5
}

/// What a timer asks the session to do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Due {
    Heartbeat,
    TestRequest(String),
    /// The client sent nothing for `after` (2.4 × HeartBtInt). `test_request`
    /// is the TestReqID that got no answer, if one went out.
    TimedOut {
        after: Duration,
        test_request: Option<String>,
    },
}

/// The timers of one connection. They run from the Logon reply until a
/// Logout, a timeout or `stop`.
#[derive(Debug, Default)]
pub(crate) struct Heartbeats {
    running: Option<Timers>,
    test_requests_sent: u32,
}

#[derive(Debug)]
struct Timers {
    interval: Duration,
    last_sent: Instant,
    last_received: Instant,
    /// The TestReqID sparring waits for an answer to.
    test_request: Option<String>,
}

impl Timers {
    fn heartbeat_at(&self) -> Option<Instant> {
        // No heartbeats while a TestRequest is out, as in QuickFIX.
        self.test_request
            .is_none()
            .then(|| self.last_sent + self.interval)
    }

    fn test_request_at(&self) -> Option<Instant> {
        self.test_request
            .is_none()
            .then(|| self.last_received + test_request_after(self.interval))
    }

    fn timeout_at(&self) -> Instant {
        self.last_received + timeout_after(self.interval)
    }
}

impl Heartbeats {
    /// Starts the timers; an interval of zero means no heartbeats, as in FIX.
    pub(crate) fn start(&mut self, interval: Duration, now: Instant) {
        self.running = (!interval.is_zero()).then_some(Timers {
            interval,
            last_sent: now,
            last_received: now,
            test_request: None,
        });
    }

    pub(crate) fn stop(&mut self) {
        self.running = None;
    }

    pub(crate) fn sent(&mut self, now: Instant) {
        if let Some(timers) = &mut self.running {
            timers.last_sent = now;
        }
    }

    pub(crate) fn received(&mut self, now: Instant) {
        if let Some(timers) = &mut self.running {
            timers.last_received = now;
            timers.test_request = None;
        }
    }

    /// When the next timer fires, if any runs.
    pub(crate) fn next_at(&self) -> Option<Instant> {
        let timers = self.running.as_ref()?;
        [
            timers.heartbeat_at(),
            timers.test_request_at(),
            Some(timers.timeout_at()),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The timer that has fired at `now`, if any. A timeout also stops the timers.
    pub(crate) fn due(&mut self, now: Instant) -> Option<Due> {
        let timers = self.running.as_mut()?;
        if now >= timers.timeout_at() {
            let due = Due::TimedOut {
                after: timeout_after(timers.interval),
                test_request: timers.test_request.take(),
            };
            self.running = None;
            return Some(due);
        }
        if timers.test_request_at().is_some_and(|at| now >= at) {
            self.test_requests_sent += 1;
            let id = format!("TEST-{}", self.test_requests_sent);
            timers.test_request = Some(id.clone());
            return Some(Due::TestRequest(id));
        }
        timers
            .heartbeat_at()
            .is_some_and(|at| now >= at)
            .then_some(Due::Heartbeat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn started(at: Instant) -> Heartbeats {
        let mut heartbeats = Heartbeats::default();
        heartbeats.start(SECOND, at);
        heartbeats
    }

    #[test]
    fn a_silent_client_gets_a_heartbeat_then_a_test_request_then_times_out() {
        let t0 = Instant::now();
        let mut heartbeats = started(t0);
        assert_eq!(heartbeats.next_at(), Some(t0 + SECOND));
        assert_eq!(heartbeats.due(t0 + SECOND), Some(Due::Heartbeat));
        heartbeats.sent(t0 + SECOND);

        let at = t0 + Duration::from_millis(1200);
        assert_eq!(heartbeats.next_at(), Some(at));
        assert_eq!(heartbeats.due(at), Some(Due::TestRequest("TEST-1".into())));
        heartbeats.sent(at);

        // No heartbeat while the TestRequest is out: the timeout is next.
        let at = t0 + Duration::from_millis(2400);
        assert_eq!(heartbeats.next_at(), Some(at));
        assert_eq!(heartbeats.due(at - Duration::from_millis(1)), None);
        assert_eq!(
            heartbeats.due(at),
            Some(Due::TimedOut {
                after: Duration::from_millis(2400),
                test_request: Some("TEST-1".into()),
            })
        );
        assert_eq!(heartbeats.next_at(), None);
    }

    #[test]
    fn a_message_from_the_client_answers_the_test_request() {
        let t0 = Instant::now();
        let mut heartbeats = started(t0);
        let at = t0 + Duration::from_millis(1200);
        heartbeats.due(at);
        heartbeats.sent(at);
        heartbeats.received(at + Duration::from_millis(10));

        assert_eq!(heartbeats.next_at(), Some(at + SECOND));
        let again = at + Duration::from_millis(10) + Duration::from_millis(1200);
        heartbeats.sent(again);
        assert_eq!(
            heartbeats.due(again),
            Some(Due::TestRequest("TEST-2".into()))
        );
    }

    #[test]
    fn a_zero_interval_or_a_stop_means_no_timers() {
        let t0 = Instant::now();
        let mut heartbeats = Heartbeats::default();
        heartbeats.start(Duration::ZERO, t0);
        assert_eq!(heartbeats.next_at(), None);

        let mut heartbeats = started(t0);
        heartbeats.stop();
        assert_eq!(heartbeats.due(t0 + 10 * SECOND), None);
    }
}
