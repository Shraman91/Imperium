//! Virtual MAC and IPv4 CIDR address types with strict validation.

use crate::CoreError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::net::Ipv4Addr;
use std::str::FromStr;

/// IEEE 802 6-byte MAC address serialized as lowercase colon-separated hex.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct MacAddr([u8; 6]);

impl MacAddr {
    /// All-zero MAC address.
    pub const ZERO: Self = Self([0; 6]);
    /// Ethernet broadcast MAC address (`ff:ff:ff:ff:ff:ff`).
    pub const BROADCAST: Self = Self([0xff; 6]);

    /// Construct a `MacAddr` from raw octets.
    pub const fn new(octets: [u8; 6]) -> Self {
        Self(octets)
    }

    /// Return raw octets.
    pub const fn octets(self) -> [u8; 6] {
        self.0
    }

    /// True if all octets are zero.
    pub const fn is_zero(self) -> bool {
        matches!(self.0, [0, 0, 0, 0, 0, 0])
    }

    /// True if equal to `ff:ff:ff:ff:ff:ff`.
    pub const fn is_broadcast(self) -> bool {
        matches!(self.0, [0xff, 0xff, 0xff, 0xff, 0xff, 0xff])
    }

    /// True if the I/G (multicast) bit is set.
    pub const fn is_multicast(self) -> bool {
        (self.0[0] & 0x01) != 0
    }

    /// True if valid as a unicast station address (non-zero, non-multicast).
    pub const fn is_unicast(self) -> bool {
        !self.is_zero() && !self.is_multicast()
    }
}

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

impl FromStr for MacAddr {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() != 6 {
            return Err(CoreError::InvalidMacAddress(s.to_string()));
        }
        let mut octets = [0u8; 6];
        for (dst, part) in octets.iter_mut().zip(parts) {
            if part.len() != 2 || !part.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err(CoreError::InvalidMacAddress(s.to_string()));
            }
            *dst = u8::from_str_radix(part, 16)
                .map_err(|_| CoreError::InvalidMacAddress(s.to_string()))?;
        }
        Ok(Self(octets))
    }
}

impl Serialize for MacAddr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for MacAddr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// IPv4 address paired with a validated CIDR prefix length (`0..=32`).
///
/// Preserves host bits so interface assignments like `192.168.10.42/24` remain exact.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Ipv4Cidr {
    addr: Ipv4Addr,
    prefix_len: u8,
}

impl Ipv4Cidr {
    /// Construct a validated `Ipv4Cidr`.
    pub fn new(addr: Ipv4Addr, prefix_len: u8) -> Result<Self, CoreError> {
        if prefix_len > 32 {
            return Err(CoreError::InvalidPrefixLength { addr, prefix_len });
        }
        Ok(Self { addr, prefix_len })
    }

    /// Return the exact IPv4 address (including host bits).
    pub const fn addr(self) -> Ipv4Addr {
        self.addr
    }

    /// Return the CIDR prefix length (`0..=32`).
    pub const fn prefix_len(self) -> u8 {
        self.prefix_len
    }

    /// Return the subnet mask as an integer bitmask.
    pub const fn mask_u32(self) -> u32 {
        if self.prefix_len == 0 {
            0
        } else {
            !0u32 << (32 - self.prefix_len)
        }
    }

    /// Return the subnet mask.
    pub const fn mask(self) -> Ipv4Addr {
        Ipv4Addr::from_bits(self.mask_u32())
    }

    /// Return the network base address.
    pub const fn network(self) -> Ipv4Addr {
        Ipv4Addr::from_bits(self.addr.to_bits() & self.mask_u32())
    }

    /// Return the directed broadcast address.
    pub const fn broadcast(self) -> Ipv4Addr {
        Ipv4Addr::from_bits(self.addr.to_bits() | !self.mask_u32())
    }

    /// True if `ip` belongs to this CIDR subnet.
    pub const fn contains(self, ip: Ipv4Addr) -> bool {
        let mask = self.mask_u32();
        (self.addr.to_bits() & mask) == (ip.to_bits() & mask)
    }

    /// True if both CIDRs describe the exact same subnet prefix.
    pub const fn same_subnet(self, other: Self) -> bool {
        self.prefix_len == other.prefix_len && self.network().to_bits() == other.network().to_bits()
    }
}

impl fmt::Display for Ipv4Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix_len)
    }
}

impl FromStr for Ipv4Cidr {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (addr_str, prefix_str) = s
            .split_once('/')
            .ok_or_else(|| CoreError::InvalidIpv4Cidr(s.to_string()))?;
        let addr: Ipv4Addr = addr_str
            .parse()
            .map_err(|_| CoreError::InvalidIpv4Cidr(s.to_string()))?;
        let prefix_len: u8 = prefix_str
            .parse()
            .map_err(|_| CoreError::InvalidIpv4Cidr(s.to_string()))?;
        Self::new(addr, prefix_len)
    }
}

impl Serialize for Ipv4Cidr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Ipv4Cidr {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}
