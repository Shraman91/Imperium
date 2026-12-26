//! Sandboxed typed virtual device CLI parser.
//!
//! Commands execute strictly against virtual device state inside the simulation engine;
//! shell metacharacters, subprocesses, host DNS, and host sockets are never permitted.

use crate::protocols::dns::normalize_domain;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use thiserror::Error;

/// Errors returned when parsing a virtual terminal command.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CliError {
    /// Input was empty or whitespace-only.
    #[error("empty command")]
    Empty,

    /// Command is not recognized by the virtual device CLI.
    #[error("unknown command: '{0}'")]
    UnknownCommand(String),

    /// Syntax error, disallowed metacharacter, or missing argument.
    #[error("invalid syntax: {0}")]
    InvalidSyntax(String),

    /// Numeric flag was outside safe simulation bounds.
    #[error("value {value} for '{flag}' out of range ({min}..={max})")]
    OutOfRange {
        /// Flag name.
        flag: &'static str,
        /// Supplied value.
        value: u64,
        /// Minimum allowed value.
        min: u64,
        /// Maximum allowed value.
        max: u64,
    },
}

/// Parsed Phase 3 virtual device CLI command.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum CliCommand {
    /// Send ICMP Echo probes through the simulated network.
    Ping {
        /// Target IPv4 address.
        target: Ipv4Addr,
        /// Number of probes (`1..=100`).
        count: u16,
        /// Initial IPv4 TTL (`1..=255`).
        ttl: u8,
        /// Interval between probes in virtual milliseconds (`1..=60_000`).
        interval_ms: u64,
        /// Per-probe reply timeout in virtual milliseconds (`1..=60_000`).
        timeout_ms: u64,
    },
    /// Trace L3 hops using incrementing-TTL ICMP Echo probes (documented approximation).
    Traceroute {
        /// Target IPv4 address.
        target: Ipv4Addr,
        /// Maximum hop limit (`1..=64`).
        max_hops: u8,
        /// Probes sent per hop (`1..=5`).
        probes_per_hop: u8,
        /// Per-probe reply timeout in virtual milliseconds (`1..=60_000`).
        timeout_ms: u64,
    },
    /// Display device IPv4 interface addresses.
    IpAddr,
    /// Display device IPv4 routing table.
    IpRoute,
    /// Display device ARP caches across interfaces.
    Arp,
    /// Display detailed interface state.
    ShowInterfaces,
    /// Display switch MAC forwarding table.
    ShowMacTable,
    /// Display formatted routing table.
    ShowRoutingTable,
    /// Query virtual DNS server (or cache) for a domain's `A` record.
    Nslookup {
        /// Target domain name.
        domain: String,
        /// Optional explicit virtual DNS server IPv4 address.
        server: Option<Ipv4Addr>,
    },
    /// Query virtual DNS server with verbose formatted output.
    Dig {
        /// Target domain name.
        domain: String,
        /// Optional explicit virtual DNS server IPv4 address.
        server: Option<Ipv4Addr>,
    },
    /// Display bound UDP ports and TCP connection states on the virtual device.
    Netstat,
}

const DISALLOWED_CHARS: [char; 10] = [';', '|', '&', '`', '$', '(', ')', '<', '>', '\\'];

/// Strictly parse a virtual terminal command line into a [`CliCommand`].
pub fn parse_cli_command(line: &str) -> Result<CliCommand, CliError> {
    if line.chars().any(|c| DISALLOWED_CHARS.contains(&c)) {
        return Err(CliError::InvalidSyntax(
            "shell metacharacters are not allowed in virtual CLI".to_string(),
        ));
    }
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let Some((cmd, args)) = tokens.split_first() else {
        return Err(CliError::Empty);
    };

    match *cmd {
        "ping" => parse_ping(args),
        "traceroute" => parse_traceroute(args),
        "ip" => match args {
            ["addr"] => Ok(CliCommand::IpAddr),
            ["route"] => Ok(CliCommand::IpRoute),
            _ => Err(CliError::InvalidSyntax(
                "usage: ip <addr|route>".to_string(),
            )),
        },
        "arp" if args.is_empty() => Ok(CliCommand::Arp),
        "arp" => Err(CliError::InvalidSyntax("usage: arp".to_string())),
        "show" => match args {
            ["interfaces"] => Ok(CliCommand::ShowInterfaces),
            ["mac-table"] => Ok(CliCommand::ShowMacTable),
            ["routing-table"] => Ok(CliCommand::ShowRoutingTable),
            _ => Err(CliError::InvalidSyntax(
                "usage: show <interfaces|mac-table|routing-table>".to_string(),
            )),
        },
        "nslookup" => parse_dns_cmd(args, false),
        "dig" => parse_dns_cmd(args, true),
        "netstat" if args.is_empty() => Ok(CliCommand::Netstat),
        "netstat" => Err(CliError::InvalidSyntax("usage: netstat".to_string())),
        other => Err(CliError::UnknownCommand(other.to_string())),
    }
}

fn parse_ping(args: &[&str]) -> Result<CliCommand, CliError> {
    let mut target: Option<Ipv4Addr> = None;
    let mut count: u16 = 4;
    let mut ttl: u8 = 64;
    let mut interval_ms: u64 = 1_000;
    let mut timeout_ms: u64 = 2_000;

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-c" => {
                let raw = next_arg(args, &mut i, "-c")?;
                let val = parse_u64(raw, "-c")?;
                check_range("-c", val, 1, 100)?;
                count = val as u16;
            }
            "-t" => {
                let raw = next_arg(args, &mut i, "-t")?;
                let val = parse_u64(raw, "-t")?;
                check_range("-t", val, 1, 255)?;
                ttl = val as u8;
            }
            "-i" => {
                let raw = next_arg(args, &mut i, "-i")?;
                let val = parse_u64(raw, "-i")?;
                check_range("-i", val, 1, 60_000)?;
                interval_ms = val;
            }
            "-W" => {
                let raw = next_arg(args, &mut i, "-W")?;
                let val = parse_u64(raw, "-W")?;
                check_range("-W", val, 1, 60_000)?;
                timeout_ms = val;
            }
            token if token.starts_with('-') => {
                return Err(CliError::InvalidSyntax(format!(
                    "unknown ping flag '{token}'"
                )));
            }
            ip_str => {
                if target.is_some() {
                    return Err(CliError::InvalidSyntax(
                        "unexpected extra positional argument".to_string(),
                    ));
                }
                target =
                    Some(ip_str.parse::<Ipv4Addr>().map_err(|_| {
                        CliError::InvalidSyntax(format!("invalid IPv4 '{ip_str}'"))
                    })?);
            }
        }
        i += 1;
    }

    let target = target.ok_or_else(|| {
        CliError::InvalidSyntax(
            "usage: ping <ipv4> [-c count] [-t ttl] [-i interval_ms] [-W timeout_ms]".to_string(),
        )
    })?;
    Ok(CliCommand::Ping {
        target,
        count,
        ttl,
        interval_ms,
        timeout_ms,
    })
}

fn parse_traceroute(args: &[&str]) -> Result<CliCommand, CliError> {
    let mut target: Option<Ipv4Addr> = None;
    let mut max_hops: u8 = 30;
    let mut probes_per_hop: u8 = 3;
    let mut timeout_ms: u64 = 2_000;

    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "-m" => {
                let raw = next_arg(args, &mut i, "-m")?;
                let val = parse_u64(raw, "-m")?;
                check_range("-m", val, 1, 64)?;
                max_hops = val as u8;
            }
            "-q" => {
                let raw = next_arg(args, &mut i, "-q")?;
                let val = parse_u64(raw, "-q")?;
                check_range("-q", val, 1, 5)?;
                probes_per_hop = val as u8;
            }
            "-W" => {
                let raw = next_arg(args, &mut i, "-W")?;
                let val = parse_u64(raw, "-W")?;
                check_range("-W", val, 1, 60_000)?;
                timeout_ms = val;
            }
            token if token.starts_with('-') => {
                return Err(CliError::InvalidSyntax(format!(
                    "unknown traceroute flag '{token}'"
                )));
            }
            ip_str => {
                if target.is_some() {
                    return Err(CliError::InvalidSyntax(
                        "unexpected extra positional argument".to_string(),
                    ));
                }
                target =
                    Some(ip_str.parse::<Ipv4Addr>().map_err(|_| {
                        CliError::InvalidSyntax(format!("invalid IPv4 '{ip_str}'"))
                    })?);
            }
        }
        i += 1;
    }

    let target = target.ok_or_else(|| {
        CliError::InvalidSyntax(
            "usage: traceroute <ipv4> [-m max_hops] [-q probes] [-W timeout_ms]".to_string(),
        )
    })?;
    Ok(CliCommand::Traceroute {
        target,
        max_hops,
        probes_per_hop,
        timeout_ms,
    })
}

fn next_arg<'a>(args: &'a [&str], idx: &mut usize, flag: &str) -> Result<&'a str, CliError> {
    *idx += 1;
    args.get(*idx)
        .copied()
        .ok_or_else(|| CliError::InvalidSyntax(format!("missing value for flag '{flag}'")))
}

fn parse_u64(raw: &str, flag: &str) -> Result<u64, CliError> {
    raw.parse::<u64>()
        .map_err(|_| CliError::InvalidSyntax(format!("invalid integer '{raw}' for '{flag}'")))
}

fn parse_dns_cmd(args: &[&str], is_dig: bool) -> Result<CliCommand, CliError> {
    if args.is_empty() || args.len() > 2 {
        return Err(CliError::InvalidSyntax(if is_dig {
            "usage: dig <domain> [@server_ip|server_ip]".to_string()
        } else {
            "usage: nslookup <domain> [server_ip]".to_string()
        }));
    }
    let domain = normalize_domain(args[0])
        .map_err(|_| CliError::InvalidSyntax(format!("invalid domain '{}'", args[0])))?;
    let server = if let Some(raw_srv) = args.get(1) {
        let stripped = raw_srv.strip_prefix('@').unwrap_or(raw_srv);
        Some(
            stripped
                .parse::<Ipv4Addr>()
                .map_err(|_| CliError::InvalidSyntax(format!("invalid DNS server '{raw_srv}'")))?,
        )
    } else {
        None
    };
    if is_dig {
        Ok(CliCommand::Dig { domain, server })
    } else {
        Ok(CliCommand::Nslookup { domain, server })
    }
}

fn check_range(flag: &'static str, value: u64, min: u64, max: u64) -> Result<(), CliError> {
    if value < min || value > max {
        Err(CliError::OutOfRange {
            flag,
            value,
            min,
            max,
        })
    } else {
        Ok(())
    }
}
