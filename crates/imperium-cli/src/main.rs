//! Headless CLI runner for IMPERIUM simulation fixtures and deterministic replay verification.

use imperium_engine::{EngineError, ReplayTrace, replay_trace};
use std::env;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use thiserror::Error;

const DEFAULT_MAX_EVENTS: u64 = 1_000_000;
const MAX_FIXTURE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Error)]
enum CliError {
    #[error(
        "usage: imperium-cli <run|verify-replay> --fixture <path> [--seed <u64>] [--max-events <u64>] [--json]"
    )]
    Usage,

    #[error("unknown argument '{0}'")]
    UnknownArg(String),

    #[error("missing required value for '{0}'")]
    MissingValue(&'static str),

    #[error("invalid integer for '{flag}': '{value}'")]
    InvalidInt { flag: &'static str, value: String },

    #[error("fixture '{path}' exceeds max size ({size} > {MAX_FIXTURE_BYTES} bytes)")]
    FixtureTooLarge { path: String, size: u64 },

    #[error("failed reading fixture '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },

    #[error("invalid fixture JSON: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Engine(#[from] EngineError),

    #[error("replay determinism mismatch: first={first} second={second}")]
    ReplayMismatch { first: String, second: String },
}

enum Command {
    Run {
        fixture: PathBuf,
        seed: Option<u64>,
        max_events: u64,
        json: bool,
    },
    VerifyReplay {
        fixture: PathBuf,
        seed: Option<u64>,
        max_events: u64,
    },
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, CliError> {
    let mut iter = args.into_iter();
    let Some(subcmd) = iter.next() else {
        return Err(CliError::Usage);
    };
    let is_verify = match subcmd.as_str() {
        "run" => false,
        "verify-replay" => true,
        _ => return Err(CliError::Usage),
    };

    let mut fixture: Option<PathBuf> = None;
    let mut seed: Option<u64> = None;
    let mut max_events: u64 = DEFAULT_MAX_EVENTS;
    let mut json = false;

    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--fixture" => {
                let value = iter.next().ok_or(CliError::MissingValue("--fixture"))?;
                fixture = Some(PathBuf::from(value));
            }
            "--seed" => {
                let value = iter.next().ok_or(CliError::MissingValue("--seed"))?;
                seed = Some(value.parse::<u64>().map_err(|_| CliError::InvalidInt {
                    flag: "--seed",
                    value,
                })?);
            }
            "--max-events" => {
                let value = iter.next().ok_or(CliError::MissingValue("--max-events"))?;
                max_events = value.parse::<u64>().map_err(|_| CliError::InvalidInt {
                    flag: "--max-events",
                    value,
                })?;
            }
            "--json" if !is_verify => {
                json = true;
            }
            other => return Err(CliError::UnknownArg(other.to_string())),
        }
    }

    let fixture = fixture.ok_or(CliError::Usage)?;
    if is_verify {
        Ok(Command::VerifyReplay {
            fixture,
            seed,
            max_events,
        })
    } else {
        Ok(Command::Run {
            fixture,
            seed,
            max_events,
            json,
        })
    }
}

fn load_fixture(path: &PathBuf, seed_override: Option<u64>) -> Result<ReplayTrace, CliError> {
    let display = path.display().to_string();
    let meta = fs::metadata(path).map_err(|source| CliError::Io {
        path: display.clone(),
        source,
    })?;
    if meta.len() > MAX_FIXTURE_BYTES {
        return Err(CliError::FixtureTooLarge {
            path: display,
            size: meta.len(),
        });
    }
    let raw = fs::read_to_string(path).map_err(|source| CliError::Io {
        path: display,
        source,
    })?;
    let mut trace: ReplayTrace = serde_json::from_str(&raw)?;
    if let Some(seed) = seed_override {
        trace.initial_seed = seed;
    }
    Ok(trace)
}

fn run() -> Result<(), CliError> {
    match parse_args(env::args().skip(1))? {
        Command::Run {
            fixture,
            seed,
            max_events,
            json,
        } => {
            let trace = load_fixture(&fixture, seed)?;
            let report = replay_trace(&trace, max_events)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "final_time_ns={} events={} delivered={} dropped={} expired={} state_hash={}",
                    report.final_time.as_nanos(),
                    report.stats.events_executed,
                    report.stats.packets_delivered,
                    report.stats.packets_dropped,
                    report.stats.packets_expired,
                    report.state_hash
                );
            }
        }
        Command::VerifyReplay {
            fixture,
            seed,
            max_events,
        } => {
            let trace = load_fixture(&fixture, seed)?;
            let first = replay_trace(&trace, max_events)?;
            let second = replay_trace(&trace, max_events)?;
            if first != second {
                return Err(CliError::ReplayMismatch {
                    first: first.state_hash,
                    second: second.state_hash,
                });
            }
            println!(
                "REPLAY VERIFIED final_time_ns={} events={} delivered={} dropped={} expired={} state_hash={}",
                first.final_time.as_nanos(),
                first.stats.events_executed,
                first.stats.packets_delivered,
                first.stats.packets_dropped,
                first.stats.packets_expired,
                first.state_hash
            );
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}
