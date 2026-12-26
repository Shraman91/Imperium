//! UDP datagram model and binary wire codec.
//!
//! # Educational Simplifications (Not Full RFC 768)
//! - Checksum calculation/verification is omitted (encoded as `0`).

use crate::NetError;
use serde::{Deserialize, Serialize};

/// Fixed length of a UDP header in bytes.
pub const UDP_HEADER_LEN: usize = 8;
/// Maximum UDP payload fitting inside a 1480-byte IPv4 payload.
pub const MAX_UDP_PAYLOAD: usize = 1_472;

/// UDP datagram carrying raw payload bytes.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct UdpDatagram {
    /// Source port (`0..=65535`).
    pub src_port: u16,
    /// Destination port (`0..=65535`).
    pub dst_port: u16,
    /// Datagram payload bytes (`0..=1472`).
    pub payload: Vec<u8>,
}

impl UdpDatagram {
    /// Encode to canonical 8-byte header + payload bytes (checksum field `0`).
    pub fn encode(&self) -> Result<Vec<u8>, NetError> {
        if self.payload.len() > MAX_UDP_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: self.payload.len(),
                max: MAX_UDP_PAYLOAD,
            });
        }
        let len = (UDP_HEADER_LEN + self.payload.len()) as u16;
        let mut out = Vec::with_capacity(len as usize);
        out.extend_from_slice(&self.src_port.to_be_bytes());
        out.extend_from_slice(&self.dst_port.to_be_bytes());
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // checksum omitted
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    /// Decode and validate a UDP datagram from wire bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() < UDP_HEADER_LEN {
            return Err(NetError::InvalidUdpPacket(format!(
                "truncated UDP header: {} bytes (minimum {UDP_HEADER_LEN})",
                bytes.len()
            )));
        }
        let src_port = u16::from_be_bytes([bytes[0], bytes[1]]);
        let dst_port = u16::from_be_bytes([bytes[2], bytes[3]]);
        let length = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
        if length < UDP_HEADER_LEN || length > bytes.len() {
            return Err(NetError::InvalidUdpPacket(format!(
                "invalid UDP length {length} for buffer len {}",
                bytes.len()
            )));
        }
        let payload_len = length - UDP_HEADER_LEN;
        if payload_len > MAX_UDP_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: payload_len,
                max: MAX_UDP_PAYLOAD,
            });
        }
        Ok(Self {
            src_port,
            dst_port,
            payload: bytes[UDP_HEADER_LEN..length].to_vec(),
        })
    }
}
