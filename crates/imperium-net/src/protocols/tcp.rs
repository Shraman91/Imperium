//! Educational TCP segment codec, state machine types, and congestion/flow-control state.
//!
//! # Simulated Behavior
//! - 20-byte TCP header wire encoding/decoding (`src_port`, `dst_port`, `seq`, `ack`, `flags`,
//!   `window`).
//! - Connection states (`CLOSED`, `LISTEN`, `SYN_SENT`, `SYN_RECEIVED`, `ESTABLISHED`,
//!   `FIN_WAIT_1`, `FIN_WAIT_2`, `CLOSE_WAIT`, `CLOSING`, `LAST_ACK`, `TIME_WAIT`).
//! - 3-way handshake, sequence/ACK tracking, Go-Back-N-style RTO retransmission on `SimTime`
//!   timers with exponential backoff, sliding receive window enforcement, basic AIMD congestion
//!   control (`cwnd` slow start + congestion avoidance, multiplicative decrease on timeout),
//!   graceful FIN close with `TIME_WAIT`, and RST abort.
//!
//! # Educational Simplifications (Not Full RFC 9293)
//! - Omits checksums (`0`), TCP options, window scaling, timestamps, SACK, delayed ACK,
//!   fast retransmit/fast recovery (3 dup ACKs), Karn's algorithm/Jacobson RTT estimator,
//!   CUBIC/BBR, PAWS, and out-of-order segment reassembly buffers (out-of-order segments are
//!   discarded and re-ACKed cumulatively via `rcv_nxt`).

use crate::NetError;
use imperium_core::{DeviceId, SimTime};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::Ipv4Addr;

/// Fixed byte length of a TCP header without options.
pub const TCP_HEADER_LEN: usize = 20;
/// Maximum TCP payload fitting inside a 1480-byte IPv4 payload.
pub const MAX_TCP_PAYLOAD: usize = 1_460;

const FLAG_FIN: u8 = 0x01;
const FLAG_SYN: u8 = 0x02;
const FLAG_RST: u8 = 0x04;
const FLAG_ACK: u8 = 0x10;

/// Subset of TCP control flags simulated in IMPERIUM.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TcpFlags {
    /// Synchronize sequence numbers.
    pub syn: bool,
    /// Acknowledge field valid.
    pub ack: bool,
    /// Sender finished sending data.
    pub fin: bool,
    /// Abort connection immediately.
    pub rst: bool,
}

impl TcpFlags {
    /// Encode flags as wire byte.
    pub const fn to_u8(self) -> u8 {
        let mut b = 0u8;
        if self.fin {
            b |= FLAG_FIN;
        }
        if self.syn {
            b |= FLAG_SYN;
        }
        if self.rst {
            b |= FLAG_RST;
        }
        if self.ack {
            b |= FLAG_ACK;
        }
        b
    }

    /// Decode flags from wire byte.
    pub const fn from_u8(raw: u8) -> Self {
        Self {
            fin: (raw & FLAG_FIN) != 0,
            syn: (raw & FLAG_SYN) != 0,
            rst: (raw & FLAG_RST) != 0,
            ack: (raw & FLAG_ACK) != 0,
        }
    }
}

/// Complete TCP segment carrying raw stream bytes.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TcpSegment {
    /// Source port.
    pub src_port: u16,
    /// Destination port.
    pub dst_port: u16,
    /// Sequence number of first byte (or SYN/FIN).
    pub seq: u32,
    /// Cumulative next expected sequence number when `flags.ack` is true.
    pub ack: u32,
    /// Control flags.
    pub flags: TcpFlags,
    /// Advertised receive window in bytes.
    pub window: u16,
    /// Payload stream bytes (`0..=1460`).
    pub payload: Vec<u8>,
}

impl TcpSegment {
    /// Encode to canonical 20-byte header + payload wire bytes (checksum `0`).
    pub fn encode(&self) -> Result<Vec<u8>, NetError> {
        if self.payload.len() > MAX_TCP_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: self.payload.len(),
                max: MAX_TCP_PAYLOAD,
            });
        }
        let mut out = Vec::with_capacity(TCP_HEADER_LEN + self.payload.len());
        out.extend_from_slice(&self.src_port.to_be_bytes());
        out.extend_from_slice(&self.dst_port.to_be_bytes());
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.ack.to_be_bytes());
        out.push(0x50); // Data offset = 5 (20 bytes)
        out.push(self.flags.to_u8());
        out.extend_from_slice(&self.window.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // checksum omitted
        out.extend_from_slice(&0u16.to_be_bytes()); // urgent pointer omitted
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    /// Decode and validate a TCP segment from wire bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() < TCP_HEADER_LEN {
            return Err(NetError::InvalidTcpPacket(format!(
                "truncated TCP header: {} bytes (minimum {TCP_HEADER_LEN})",
                bytes.len()
            )));
        }
        let data_offset_words = (bytes[12] >> 4) as usize;
        if data_offset_words != 5 {
            return Err(NetError::InvalidTcpPacket(format!(
                "unsupported TCP data offset {data_offset_words} (options not simulated)"
            )));
        }
        let payload_len = bytes.len() - TCP_HEADER_LEN;
        if payload_len > MAX_TCP_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: payload_len,
                max: MAX_TCP_PAYLOAD,
            });
        }
        Ok(Self {
            src_port: u16::from_be_bytes([bytes[0], bytes[1]]),
            dst_port: u16::from_be_bytes([bytes[2], bytes[3]]),
            seq: u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            ack: u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            flags: TcpFlags::from_u8(bytes[13]),
            window: u16::from_be_bytes([bytes[14], bytes[15]]),
            payload: bytes[TCP_HEADER_LEN..].to_vec(),
        })
    }
}

/// Standard TCP connection states.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum TcpState {
    /// No active connection.
    Closed,
    /// Passively waiting for incoming `SYN`.
    Listen,
    /// Active open sent `SYN`, awaiting `SYN+ACK`.
    SynSent,
    /// Passive open received `SYN` and sent `SYN+ACK`, awaiting `ACK`.
    SynReceived,
    /// Full-duplex connection open.
    Established,
    /// Local close sent `FIN`, awaiting peer `ACK` / `FIN`.
    FinWait1,
    /// Peer `ACK`ed local `FIN`, awaiting peer `FIN`.
    FinWait2,
    /// Peer sent `FIN` first; awaiting local close.
    CloseWait,
    /// Simultaneous close awaiting final `ACK`.
    Closing,
    /// Sent final `FIN` after `CLOSE_WAIT`, awaiting peer `ACK`.
    LastAck,
    /// Waiting `time_wait_ns` before transitioning to `Closed`.
    TimeWait,
}

/// Tunable parameters governing an educational TCP connection.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TcpConfig {
    /// Maximum segment payload size in bytes (`1..=1460`).
    pub mss: usize,
    /// Initial congestion window (`cwnd`) in bytes.
    pub init_cwnd_bytes: u32,
    /// Initial slow-start threshold (`ssthresh`) in bytes.
    pub init_ssthresh_bytes: u32,
    /// Advertised receive window in bytes.
    pub rcv_window_bytes: u16,
    /// Initial retransmission timeout (virtual nanoseconds).
    pub initial_rto_ns: u64,
    /// Maximum backed-off retransmission timeout (virtual nanoseconds).
    pub max_rto_ns: u64,
    /// Maximum consecutive RTO retransmits before aborting to `Closed`.
    pub max_retransmits: u8,
    /// `TIME_WAIT` duration in virtual nanoseconds.
    pub time_wait_ns: u64,
}

impl Default for TcpConfig {
    fn default() -> Self {
        Self {
            mss: 512,
            init_cwnd_bytes: 512,
            init_ssthresh_bytes: 4_096,
            rcv_window_bytes: 4_096,
            initial_rto_ns: SimTime::from_millis(300).as_nanos(),
            max_rto_ns: SimTime::from_secs(5).as_nanos(),
            max_retransmits: 6,
            time_wait_ns: SimTime::from_secs(2).as_nanos(),
        }
    }
}

/// Unacknowledged segment stored for RTO retransmission.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct UnackedSegment {
    pub(crate) seg: TcpSegment,
    pub(crate) seq_end: u32,
    pub(crate) retransmits: u8,
}

/// Per-endpoint TCP control block (TCB).
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TcpConnection {
    pub(crate) conn_id: u64,
    pub(crate) device_id: DeviceId,
    pub(crate) local_ip: Ipv4Addr,
    pub(crate) local_port: u16,
    pub(crate) remote_ip: Ipv4Addr,
    pub(crate) remote_port: u16,
    pub(crate) state: TcpState,
    pub(crate) config: TcpConfig,
    pub(crate) snd_una: u32,
    pub(crate) snd_nxt: u32,
    pub(crate) rcv_nxt: u32,
    pub(crate) peer_window: u16,
    pub(crate) cwnd: u32,
    pub(crate) ssthresh: u32,
    pub(crate) rto_ns: u64,
    pub(crate) rto_generation: u64,
    pub(crate) time_wait_generation: u64,
    pub(crate) send_queue: VecDeque<u8>,
    pub(crate) close_requested: bool,
    pub(crate) unacked: VecDeque<UnackedSegment>,
    pub(crate) recv_buf: Vec<u8>,
    pub(crate) retransmit_count: u64,
}

impl TcpConnection {
    /// Connection identifier.
    pub const fn conn_id(&self) -> u64 {
        self.conn_id
    }

    /// Owning device.
    pub const fn device_id(&self) -> DeviceId {
        self.device_id
    }

    /// Local port.
    pub const fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Remote IPv4 address.
    pub const fn remote_ip(&self) -> Ipv4Addr {
        self.remote_ip
    }

    /// Remote port.
    pub const fn remote_port(&self) -> u16 {
        self.remote_port
    }

    /// Current TCP state machine state.
    pub const fn state(&self) -> TcpState {
        self.state
    }

    /// Oldest unacknowledged send sequence number.
    pub const fn snd_una(&self) -> u32 {
        self.snd_una
    }

    /// Next sequence number to transmit.
    pub const fn snd_nxt(&self) -> u32 {
        self.snd_nxt
    }

    /// Next expected incoming sequence number.
    pub const fn rcv_nxt(&self) -> u32 {
        self.rcv_nxt
    }

    /// Current congestion window (`cwnd`) in bytes.
    pub const fn cwnd(&self) -> u32 {
        self.cwnd
    }

    /// Current slow-start threshold (`ssthresh`) in bytes.
    pub const fn ssthresh(&self) -> u32 {
        self.ssthresh
    }

    /// Last receive window advertised by peer.
    pub const fn peer_window(&self) -> u16 {
        self.peer_window
    }

    /// Total RTO retransmissions triggered by this endpoint.
    pub const fn retransmit_count(&self) -> u64 {
        self.retransmit_count
    }

    /// Bytes received in order from peer.
    pub fn received_data(&self) -> &[u8] {
        &self.recv_buf
    }

    /// Effective send window in bytes (`min(cwnd, peer_window)`).
    pub fn effective_window(&self) -> u32 {
        self.cwnd.min(self.peer_window as u32)
    }

    /// Bytes currently in flight (`snd_nxt - snd_una`).
    pub const fn bytes_in_flight(&self) -> u32 {
        self.snd_nxt.wrapping_sub(self.snd_una)
    }
}
