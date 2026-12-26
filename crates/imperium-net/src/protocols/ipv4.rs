//! IPv4 packet model and binary wire codec.
//!
//! # Simulated Behavior
//! - 20-byte IPv4 header encoding/decoding (`version = 4`, `IHL = 5`, `total_len`, `ttl`,
//!   `protocol`, `src_ip`, `dst_ip`) with payload MTU validation (`<= 1480` bytes).
//!
//! # Educational Simplifications (Not Full RFC 791)
//! - Omits IP options, DSCP/ECN congestion signaling, fragmentation/reassembly, and
//!   per-hop header checksum calculation/verification (checksum field encoded as `0`).

use crate::NetError;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// Fixed length of a minimal IPv4 header without options.
pub const IPV4_HEADER_LEN: usize = 20;
/// Maximum IPv4 payload fitting inside a standard 1500-byte Ethernet payload.
pub const MAX_IPV4_PAYLOAD: usize = 1_480;

/// IPv4 protocol field values supported through Phase 4.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum IpProtocol {
    /// Internet Control Message Protocol (`1`).
    Icmp,
    /// Transmission Control Protocol (`6`).
    Tcp,
    /// User Datagram Protocol (`17`).
    Udp,
    /// Unrecognized or unimplemented protocol number.
    Unknown(u8),
}

impl IpProtocol {
    /// Encode as wire protocol number.
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Icmp => 1,
            Self::Tcp => 6,
            Self::Udp => 17,
            Self::Unknown(v) => v,
        }
    }

    /// Decode from wire protocol number.
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Icmp,
            6 => Self::Tcp,
            17 => Self::Udp,
            other => Self::Unknown(other),
        }
    }
}

/// Minimal 20-byte IPv4 header.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ipv4Header {
    /// Remaining Layer 3 hop limit.
    pub ttl: u8,
    /// Encapsulated L4/control protocol.
    pub protocol: IpProtocol,
    /// Source IPv4 address.
    pub src_ip: Ipv4Addr,
    /// Destination IPv4 address.
    pub dst_ip: Ipv4Addr,
}

/// Complete IPv4 packet carrying raw payload bytes.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Ipv4Packet {
    /// IPv4 header.
    pub header: Ipv4Header,
    /// Payload bytes (`0..=1480`).
    pub payload: Vec<u8>,
}

impl Ipv4Packet {
    /// Encode to canonical big-endian wire bytes (checksum field left `0`).
    pub fn encode(&self) -> Result<Vec<u8>, NetError> {
        if self.payload.len() > MAX_IPV4_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: self.payload.len(),
                max: MAX_IPV4_PAYLOAD,
            });
        }
        let total_len = (IPV4_HEADER_LEN + self.payload.len()) as u16;
        let mut out = Vec::with_capacity(total_len as usize);
        out.push(0x45); // Version 4, IHL 5 (20 bytes)
        out.push(0x00); // DSCP/ECN omitted
        out.extend_from_slice(&total_len.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // Identification (no fragmentation)
        out.extend_from_slice(&0u16.to_be_bytes()); // Flags + fragment offset
        out.push(self.header.ttl);
        out.push(self.header.protocol.to_u8());
        out.extend_from_slice(&0u16.to_be_bytes()); // Header checksum omitted
        out.extend_from_slice(&self.header.src_ip.octets());
        out.extend_from_slice(&self.header.dst_ip.octets());
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    /// Decode and validate an IPv4 packet from wire bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() < IPV4_HEADER_LEN {
            return Err(NetError::InvalidIpv4Packet(format!(
                "truncated header: {} bytes (minimum {IPV4_HEADER_LEN})",
                bytes.len()
            )));
        }
        let version = bytes[0] >> 4;
        if version != 4 {
            return Err(NetError::InvalidIpv4Packet(format!(
                "unsupported IP version {version}"
            )));
        }
        let ihl_words = (bytes[0] & 0x0f) as usize;
        if ihl_words != 5 {
            return Err(NetError::InvalidIpv4Packet(format!(
                "unsupported IHL {ihl_words} (IPv4 options not simulated)"
            )));
        }
        let total_len = u16::from_be_bytes([bytes[2], bytes[3]]) as usize;
        if total_len < IPV4_HEADER_LEN || total_len > bytes.len() {
            return Err(NetError::InvalidIpv4Packet(format!(
                "invalid total_len {total_len} for buffer len {}",
                bytes.len()
            )));
        }
        let payload_len = total_len - IPV4_HEADER_LEN;
        if payload_len > MAX_IPV4_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: payload_len,
                max: MAX_IPV4_PAYLOAD,
            });
        }
        let ttl = bytes[8];
        let protocol = IpProtocol::from_u8(bytes[9]);
        let src_ip = Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]);
        let dst_ip = Ipv4Addr::new(bytes[16], bytes[17], bytes[18], bytes[19]);
        let payload = bytes[IPV4_HEADER_LEN..total_len].to_vec();
        Ok(Self {
            header: Ipv4Header {
                ttl,
                protocol,
                src_ip,
                dst_ip,
            },
            payload,
        })
    }

    /// True if this packet encapsulates an ICMP error (`DestUnreachable` or `TimeExceeded`).
    pub fn is_icmp_error(&self) -> bool {
        if self.header.protocol != IpProtocol::Icmp {
            return false;
        }
        matches!(self.payload.first(), Some(3 | 11))
    }
}
