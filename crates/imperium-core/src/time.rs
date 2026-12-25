//! Integer virtual simulation timestamp.

use crate::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Nanoseconds per microsecond.
pub const NS_PER_MICROS: u64 = 1_000;
/// Nanoseconds per millisecond.
pub const NS_PER_MILLIS: u64 = 1_000_000;
/// Nanoseconds per second.
pub const NS_PER_SEC: u64 = 1_000_000_000;

/// Virtual simulation time represented strictly as integer nanoseconds.
#[derive(
    Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct SimTime(pub u64);

impl SimTime {
    /// Epoch start of every simulation session.
    pub const ZERO: Self = Self(0);

    /// Construct a `SimTime` from microseconds, returning `None` on overflow.
    pub const fn from_micros(us: u64) -> Self {
        Self(us.saturating_mul(NS_PER_MICROS))
    }

    /// Construct a `SimTime` from milliseconds, saturating on overflow.
    pub const fn from_millis(ms: u64) -> Self {
        Self(ms.saturating_mul(NS_PER_MILLIS))
    }

    /// Construct a `SimTime` from whole seconds, saturating on overflow.
    pub const fn from_secs(secs: u64) -> Self {
        Self(secs.saturating_mul(NS_PER_SEC))
    }

    /// Return the timestamp in integer nanoseconds.
    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    /// Add `delta_ns` nanoseconds with overflow checking.
    pub fn checked_add_ns(self, delta_ns: u64) -> Result<Self, CoreError> {
        self.0
            .checked_add(delta_ns)
            .map(Self)
            .ok_or(CoreError::TimeOverflow)
    }

    /// Add another duration represented as `SimTime` with overflow checking.
    pub fn checked_add(self, delta: Self) -> Result<Self, CoreError> {
        self.checked_add_ns(delta.0)
    }

    /// Saturating subtraction between two virtual timestamps.
    pub const fn saturating_sub(self, earlier: Self) -> Self {
        Self(self.0.saturating_sub(earlier.0))
    }
}

impl fmt::Display for SimTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let secs = self.0 / NS_PER_SEC;
        let rem_ns = self.0 % NS_PER_SEC;
        write!(f, "{secs}.{rem_ns:09}s")
    }
}
