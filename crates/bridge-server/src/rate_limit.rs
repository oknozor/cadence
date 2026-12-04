use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use tokio::time::Instant;

use crate::BoxFuture;

pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()>;

    fn time(&self) -> SystemTime {
        SystemTime::now()
    }
}

struct SystemClock {
    start: Instant,
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'_, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

pub fn system_clock() -> Arc<dyn Clock> {
    Arc::new(SystemClock {
        start: Instant::now(),
    })
}

pub struct RateLimiter {
    per: Duration,
    next: Mutex<Duration>,
    clock: Arc<dyn Clock>,
}

impl RateLimiter {
    pub fn new(per: Duration) -> Self {
        Self::with_clock(per, system_clock())
    }

    pub fn with_clock(per: Duration, clock: Arc<dyn Clock>) -> Self {
        Self {
            per,
            next: Mutex::new(Duration::ZERO),
            clock,
        }
    }

    pub async fn acquire(&self) {
        let delay = {
            let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
            let now = self.clock.now();
            let start = now.max(*next);
            *next = start.saturating_add(self.per);
            start.saturating_sub(now)
        };
        if !delay.is_zero() {
            self.pause(delay).await;
        }
    }

    pub async fn pause(&self, duration: Duration) {
        self.clock.sleep(duration).await;
    }
}
