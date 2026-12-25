//! Directional link transmission queues and integer delay/loss helpers.

use crate::{EngineError, LinkDirection, SimRng};
use imperium_core::{DeviceId, LinkConfig, MAX_LOSS_PPM, NS_PER_SEC, SimPacket, SimTime};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Compute serialization delay in nanoseconds using `u128` arithmetic rounded up (`div_ceil`).
pub fn compute_serialization_ns(packet_bytes: u64, bandwidth_bps: u64) -> Result<u64, EngineError> {
    if bandwidth_bps == 0 {
        return Err(EngineError::InvalidBandwidth(bandwidth_bps));
    }
    let bits = (packet_bytes as u128)
        .checked_mul(8)
        .ok_or(EngineError::TimeOverflow)?;
    let scaled = bits
        .checked_mul(NS_PER_SEC as u128)
        .ok_or(EngineError::TimeOverflow)?;
    let delay = scaled.div_ceil(bandwidth_bps as u128);
    u64::try_from(delay).map_err(|_| EngineError::TimeOverflow)
}

/// Deterministic integer-only packet loss check using parts-per-million probability.
pub fn should_drop_packet(rng: &mut SimRng, loss_ppm: u32) -> Result<bool, EngineError> {
    if loss_ppm > MAX_LOSS_PPM {
        return Err(EngineError::InvalidLossPpm(loss_ppm));
    }
    if loss_ppm == 0 {
        return Ok(false);
    }
    if loss_ppm == MAX_LOSS_PPM {
        return Ok(true);
    }
    Ok(rng.next_u64_below(MAX_LOSS_PPM as u64) < loss_ppm as u64)
}

/// Sample non-negative uniform jitter in `[0, max_jitter_ns]`.
pub fn sample_jitter_ns(rng: &mut SimRng, max_jitter_ns: u64) -> u64 {
    if max_jitter_ns == 0 {
        0
    } else if max_jitter_ns == u64::MAX {
        rng.next_u64()
    } else {
        rng.next_u64_below(max_jitter_ns + 1)
    }
}

/// Packet queued on a directional link transmitter along with its creation timestamp.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct QueuedFrame {
    /// Virtual timestamp when packet was created.
    pub created_at: SimTime,
    /// Enqueued packet envelope.
    pub packet: SimPacket,
}

/// Bounded FIFO transmission queue for one direction of a full-duplex link.
#[derive(Debug, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DirectionalTxQueue {
    /// Pending frames awaiting serialization.
    pub frames: VecDeque<QueuedFrame>,
    /// Total queued bytes across `frames`.
    pub queued_bytes: u64,
    /// True while a `PacketTx` event is already scheduled for this direction.
    pub tx_active: bool,
}

impl DirectionalTxQueue {
    /// Create an empty directional TX queue.
    pub const fn new() -> Self {
        Self {
            frames: VecDeque::new(),
            queued_bytes: 0,
            tx_active: false,
        }
    }

    /// Check whether a frame of `size_bytes` fits within configured packet and byte caps.
    pub fn can_accept(&self, size_bytes: u64, max_packets: usize, max_bytes: u64) -> bool {
        if self.frames.len() >= max_packets {
            return false;
        }
        self.queued_bytes
            .checked_add(size_bytes)
            .is_some_and(|total| total <= max_bytes)
    }

    /// Drain all queued frames, returning them in FIFO order and resetting counters.
    pub fn drain_all(&mut self) -> Vec<QueuedFrame> {
        self.queued_bytes = 0;
        self.tx_active = false;
        self.frames.drain(..).collect()
    }
}

/// Runtime state for a single full-duplex virtual link.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkRuntime {
    /// Active link configuration.
    pub config: LinkConfig,
    /// Queue carrying traffic from `a` to `b`.
    pub tx_a_to_b: DirectionalTxQueue,
    /// Queue carrying traffic from `b` to `a`.
    pub tx_b_to_a: DirectionalTxQueue,
}

impl LinkRuntime {
    /// Construct runtime state from a validated [`LinkConfig`].
    pub const fn new(config: LinkConfig) -> Self {
        Self {
            config,
            tx_a_to_b: DirectionalTxQueue::new(),
            tx_b_to_a: DirectionalTxQueue::new(),
        }
    }

    /// Determine direction and peer device when transmitting from `src_device`.
    pub fn direction_from(
        &self,
        src_device: DeviceId,
    ) -> Result<(LinkDirection, DeviceId), EngineError> {
        if src_device == self.config.a.device_id {
            Ok((LinkDirection::AToB, self.config.b.device_id))
        } else if src_device == self.config.b.device_id {
            Ok((LinkDirection::BToA, self.config.a.device_id))
        } else {
            Err(EngineError::DeviceNotOnLink {
                device: src_device,
                link: self.config.id,
            })
        }
    }

    /// Return the source and destination devices for a direction.
    pub const fn endpoints(&self, dir: LinkDirection) -> (DeviceId, DeviceId) {
        match dir {
            LinkDirection::AToB => (self.config.a.device_id, self.config.b.device_id),
            LinkDirection::BToA => (self.config.b.device_id, self.config.a.device_id),
        }
    }

    /// Mutable access to a direction's TX queue.
    pub const fn queue_mut(&mut self, dir: LinkDirection) -> &mut DirectionalTxQueue {
        match dir {
            LinkDirection::AToB => &mut self.tx_a_to_b,
            LinkDirection::BToA => &mut self.tx_b_to_a,
        }
    }
}
