//! Monotonic virtual simulation clock.

use crate::EngineError;
use imperium_core::SimTime;
use serde::{Deserialize, Serialize};

/// Virtual clock advanced strictly by dequeued discrete events.
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SimClock {
    now: SimTime,
}

impl SimClock {
    /// Create a clock initialized at [`SimTime::ZERO`].
    pub const fn new() -> Self {
        Self { now: SimTime::ZERO }
    }

    /// Return the current virtual timestamp.
    pub const fn now(&self) -> SimTime {
        self.now
    }

    /// Advance the clock to `target`, rejecting any backwards jump.
    pub fn advance_to(&mut self, target: SimTime) -> Result<(), EngineError> {
        if target < self.now {
            return Err(EngineError::ClockRegression {
                current: self.now.as_nanos(),
                target: target.as_nanos(),
            });
        }
        self.now = target;
        Ok(())
    }
}
