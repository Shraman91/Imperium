//! Strongly typed entity identifiers used across IMPERIUM.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! define_id {
    ($name:ident, $inner:ty, $prefix:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(
            Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub $inner);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    };
}

define_id!(
    DeviceId,
    u32,
    "dev:",
    "Unique identifier for a virtual device."
);
define_id!(
    InterfaceId,
    u32,
    "if:",
    "Identifier for a network interface scoped to its owning device."
);
define_id!(
    LinkId,
    u32,
    "link:",
    "Unique identifier for a virtual link."
);
define_id!(
    PacketId,
    u64,
    "pkt:",
    "Monotonic identifier for a simulated packet within a session."
);
define_id!(
    EventId,
    u64,
    "ev:",
    "Monotonic identifier for a scheduled simulation event within a session."
);
