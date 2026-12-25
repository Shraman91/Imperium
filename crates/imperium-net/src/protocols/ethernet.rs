//! Ethernet II frame model and binary wire codec.
//!
//! # Educational Simplifications
//! - Models the 14-byte Ethernet II header (`dst_mac`, `src_mac`, `ethertype`) and up to
//!   1500 bytes of payload.
//! - Does not include preamble, SFD, 4-byte FCS/CRC bit-error checks, or 802.1Q VLAN tags
//!   (VLAN tagging is scheduled for Phase 8).
//! - Frames shorter than 60 bytes are not zero-padded unless the caller supplies padding.

use crate::NetError;
use imperium_core::MacAddr;
use serde::{Deserialize, Serialize};

/// Byte length of an Ethernet II header (6 dst + 6 src + 2 ethertype).
pub const ETHERNET_HEADER_LEN: usize = 14;
/// Standard IEEE 802.3 maximum Ethernet payload size (MTU) in bytes.
pub const MAX_ETHERNET_PAYLOAD: usize = 1_500;

/// Supported Ethernet II EtherType values.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub enum EtherType {
    /// IPv4 payload (`0x0800`).
    Ipv4,
    /// Address Resolution Protocol (`0x0806`).
    Arp,
    /// Any other unrecognized EtherType value.
    Unknown(u16),
}

impl EtherType {
    /// Encode as big-endian 16-bit wire value.
    pub const fn to_u16(self) -> u16 {
        match self {
            Self::Ipv4 => 0x0800,
            Self::Arp => 0x0806,
            Self::Unknown(v) => v,
        }
    }

    /// Decode from big-endian 16-bit wire value.
    pub const fn from_u16(value: u16) -> Self {
        match value {
            0x0800 => Self::Ipv4,
            0x0806 => Self::Arp,
            other => Self::Unknown(other),
        }
    }
}

/// 14-byte Ethernet II frame header.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct EthernetHeader {
    /// Destination MAC address.
    pub dst_mac: MacAddr,
    /// Source MAC address.
    pub src_mac: MacAddr,
    /// Encapsulated protocol identifier.
    pub ethertype: EtherType,
}

/// Complete Ethernet II frame carrying raw encapsulated payload bytes.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct EthernetFrame {
    /// Ethernet II header.
    pub header: EthernetHeader,
    /// Encapsulated payload bytes (`0..=1500`).
    pub payload: Vec<u8>,
}

impl EthernetFrame {
    /// Encode frame to wire bytes after enforcing payload MTU bounds.
    pub fn encode(&self) -> Result<Vec<u8>, NetError> {
        if self.payload.len() > MAX_ETHERNET_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: self.payload.len(),
                max: MAX_ETHERNET_PAYLOAD,
            });
        }
        let mut buf = Vec::with_capacity(ETHERNET_HEADER_LEN + self.payload.len());
        buf.extend_from_slice(&self.header.dst_mac.octets());
        buf.extend_from_slice(&self.header.src_mac.octets());
        buf.extend_from_slice(&self.header.ethertype.to_u16().to_be_bytes());
        buf.extend_from_slice(&self.payload);
        Ok(buf)
    }

    /// Decode wire bytes into an [`EthernetFrame`] with strict length checks.
    pub fn decode(bytes: &[u8]) -> Result<Self, NetError> {
        if bytes.len() < ETHERNET_HEADER_LEN {
            return Err(NetError::TruncatedFrame {
                actual: bytes.len(),
                min: ETHERNET_HEADER_LEN,
            });
        }
        let payload_len = bytes.len() - ETHERNET_HEADER_LEN;
        if payload_len > MAX_ETHERNET_PAYLOAD {
            return Err(NetError::PayloadTooLarge {
                actual: payload_len,
                max: MAX_ETHERNET_PAYLOAD,
            });
        }
        let dst_mac = MacAddr::new([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]]);
        let src_mac = MacAddr::new([bytes[6], bytes[7], bytes[8], bytes[9], bytes[10], bytes[11]]);
        let ethertype = EtherType::from_u16(u16::from_be_bytes([bytes[12], bytes[13]]));
        let payload = bytes[ETHERNET_HEADER_LEN..].to_vec();
        Ok(Self {
            header: EthernetHeader {
                dst_mac,
                src_mac,
                ethertype,
            },
            payload,
        })
    }

    /// Return the encoded wire size in bytes.
    pub fn wire_len(&self) -> usize {
        ETHERNET_HEADER_LEN + self.payload.len()
    }
}
