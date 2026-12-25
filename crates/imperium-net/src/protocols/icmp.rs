//! ICMP packet model and binary wire codec.
//!
//! # Simulated Behavior
//! - `EchoRequest` (type 8), `EchoReply` (type 0), `DestUnreachable` (type 3), and
//!   `TimeExceeded` (type 11) with error-loop identification via [`IcmpPacket::is_error`].
//!
//! # Educational Simplifications (Not Full RFC 792)
//! - Checksum calculation/verification is omitted (encoded as `0`).
//! - ICMP error messages embed a compact fixed 14-byte summary of the invoking packet
//!   (`original_src`, `original_dst`, `original_proto`, optional ICMP `id`/`seq`) instead of
//!   the full original IPv4 header plus first 8 bytes of payload.

use crate::NetError;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// Header byte length shared by ICMP Echo messages.
pub const ICMP_HEADER_LEN: usize = 8;
/// Fixed wire length of simplified ICMP error messages (8 header + 14 summary bytes).
const ICMP_ERROR_WIRE_LEN: usize = 22;

const TYPE_ECHO_REPLY: u8 = 0;
const TYPE_DEST_UNREACHABLE: u8 = 3;
const TYPE_ECHO_REQUEST: u8 = 8;
const TYPE_TIME_EXCEEDED: u8 = 11;

/// Supported ICMP message types.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum IcmpPacket {
    /// ICMP Echo Request (type 8, code 0).
    EchoRequest {
        /// Identifier used to correlate replies with a virtual CLI session.
        id: u16,
        /// Sequence number within the session.
        seq: u16,
        /// Echo payload bytes.
        payload: Vec<u8>,
    },
    /// ICMP Echo Reply (type 0, code 0).
    EchoReply {
        /// Correlated identifier.
        id: u16,
        /// Correlated sequence number.
        seq: u16,
        /// Echoed payload bytes.
        payload: Vec<u8>,
    },
    /// ICMP Destination Unreachable (type 3).
    DestUnreachable {
        /// Sub-code (e.g., `0` = network unreachable, `1` = host unreachable).
        code: u8,
        /// Source IP of the invoking packet.
        original_src: Ipv4Addr,
        /// Destination IP of the invoking packet.
        original_dst: Ipv4Addr,
        /// IP protocol number of the invoking packet.
        original_proto: u8,
        /// Original ICMP identifier when invoking packet was ICMP Echo.
        original_icmp_id: Option<u16>,
        /// Original ICMP sequence when invoking packet was ICMP Echo.
        original_icmp_seq: Option<u16>,
    },
    /// ICMP Time Exceeded (type 11).
    TimeExceeded {
        /// Sub-code (`0` = TTL exceeded in transit).
        code: u8,
        /// Source IP of the invoking packet.
        original_src: Ipv4Addr,
        /// Destination IP of the invoking packet.
        original_dst: Ipv4Addr,
        /// IP protocol number of the invoking packet.
        original_proto: u8,
        /// Original ICMP identifier when invoking packet was ICMP Echo.
        original_icmp_id: Option<u16>,
        /// Original ICMP sequence when invoking packet was ICMP Echo.
        original_icmp_seq: Option<u16>,
    },
}

impl IcmpPacket {
    /// True if this message is an ICMP error (never trigger nested ICMP errors for it).
    pub const fn is_error(&self) -> bool {
        matches!(
            self,
            Self::DestUnreachable { .. } | Self::TimeExceeded { .. }
        )
    }

    /// Encode to wire bytes (checksum field left `0`).
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::EchoRequest { id, seq, payload } => {
                encode_echo(TYPE_ECHO_REQUEST, *id, *seq, payload)
            }
            Self::EchoReply { id, seq, payload } => {
                encode_echo(TYPE_ECHO_REPLY, *id, *seq, payload)
            }
            Self::DestUnreachable {
                code,
                original_src,
                original_dst,
                original_proto,
                original_icmp_id,
                original_icmp_seq,
            } => encode_error(
                TYPE_DEST_UNREACHABLE,
                *code,
                *original_src,
                *original_dst,
                *original_proto,
                *original_icmp_id,
                *original_icmp_seq,
            ),
            Self::TimeExceeded {
                code,
                original_src,
                original_dst,
                original_proto,
                original_icmp_id,
                original_icmp_seq,
            } => encode_error(
                TYPE_TIME_EXCEEDED,
                *code,
                *original_src,
                *original_dst,
                *original_proto,
                *original_icmp_id,
                *original_icmp_seq,
            ),
        }
    }

    /// Decode and validate an ICMP message from wire bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() < ICMP_HEADER_LEN {
            return Err(NetError::InvalidIcmpPacket(format!(
                "truncated ICMP message: {} bytes (minimum {ICMP_HEADER_LEN})",
                bytes.len()
            )));
        }
        let msg_type = bytes[0];
        let code = bytes[1];
        match msg_type {
            TYPE_ECHO_REQUEST => {
                let id = u16::from_be_bytes([bytes[4], bytes[5]]);
                let seq = u16::from_be_bytes([bytes[6], bytes[7]]);
                Ok(Self::EchoRequest {
                    id,
                    seq,
                    payload: bytes[ICMP_HEADER_LEN..].to_vec(),
                })
            }
            TYPE_ECHO_REPLY => {
                let id = u16::from_be_bytes([bytes[4], bytes[5]]);
                let seq = u16::from_be_bytes([bytes[6], bytes[7]]);
                Ok(Self::EchoReply {
                    id,
                    seq,
                    payload: bytes[ICMP_HEADER_LEN..].to_vec(),
                })
            }
            TYPE_DEST_UNREACHABLE | TYPE_TIME_EXCEEDED => {
                if bytes.len() != ICMP_ERROR_WIRE_LEN {
                    return Err(NetError::InvalidIcmpPacket(format!(
                        "expected {ICMP_ERROR_WIRE_LEN} bytes for ICMP error, got {}",
                        bytes.len()
                    )));
                }
                let has_icmp = bytes[7] != 0;
                let original_src = Ipv4Addr::new(bytes[8], bytes[9], bytes[10], bytes[11]);
                let original_dst = Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]);
                let original_proto = bytes[16];
                let (original_icmp_id, original_icmp_seq) = if has_icmp {
                    (
                        Some(u16::from_be_bytes([bytes[18], bytes[19]])),
                        Some(u16::from_be_bytes([bytes[20], bytes[21]])),
                    )
                } else {
                    (None, None)
                };
                if msg_type == TYPE_DEST_UNREACHABLE {
                    Ok(Self::DestUnreachable {
                        code,
                        original_src,
                        original_dst,
                        original_proto,
                        original_icmp_id,
                        original_icmp_seq,
                    })
                } else {
                    Ok(Self::TimeExceeded {
                        code,
                        original_src,
                        original_dst,
                        original_proto,
                        original_icmp_id,
                        original_icmp_seq,
                    })
                }
            }
            other => Err(NetError::InvalidIcmpPacket(format!(
                "unsupported ICMP type {other}"
            ))),
        }
    }
}

fn encode_echo(msg_type: u8, id: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ICMP_HEADER_LEN + payload.len());
    out.push(msg_type);
    out.push(0); // code
    out.extend_from_slice(&0u16.to_be_bytes()); // checksum omitted
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn encode_error(
    msg_type: u8,
    code: u8,
    original_src: Ipv4Addr,
    original_dst: Ipv4Addr,
    original_proto: u8,
    original_icmp_id: Option<u16>,
    original_icmp_seq: Option<u16>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(ICMP_ERROR_WIRE_LEN);
    out.push(msg_type);
    out.push(code);
    out.extend_from_slice(&0u16.to_be_bytes()); // checksum omitted
    out.extend_from_slice(&[0, 0, 0]); // unused
    let has_icmp = u8::from(original_icmp_id.is_some() && original_icmp_seq.is_some());
    out.push(has_icmp);
    out.extend_from_slice(&original_src.octets());
    out.extend_from_slice(&original_dst.octets());
    out.push(original_proto);
    out.push(0); // reserved
    out.extend_from_slice(&original_icmp_id.unwrap_or(0).to_be_bytes());
    out.extend_from_slice(&original_icmp_seq.unwrap_or(0).to_be_bytes());
    out
}
