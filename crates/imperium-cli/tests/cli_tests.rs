//! Integration tests for the headless `imperium-cli` binary.

use std::path::PathBuf;
use std::process::Command;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[test]
fn cli_runs_point_to_point_fixture_json() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_imperium-cli"))
        .args([
            "run",
            "--fixture",
            fixture_path("phase1_point_to_point.json")
                .to_str()
                .ok_or("non-utf8 fixture path")?,
            "--json",
        ])
        .output()?;
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(report["final_time"], 6_000_000);
    assert_eq!(report["stats"]["packets_delivered"], 1);
    assert_eq!(report["stats"]["packets_dropped"], 0);
    assert_eq!(report["state_hash"].as_str().map(str::len), Some(64));
    Ok(())
}

#[test]
fn cli_verify_replay_succeeds_on_congested_fixture() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_imperium-cli"))
        .args([
            "verify-replay",
            "--fixture",
            fixture_path("phase1_congested_link.json")
                .to_str()
                .ok_or("non-utf8 fixture path")?,
            "--seed",
            "999",
        ])
        .output()?;
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("REPLAY VERIFIED"));
    assert!(stdout.contains("delivered=2"));
    assert!(stdout.contains("dropped=2"));
    Ok(())
}

#[test]
fn cli_rejects_unknown_subcommand() -> TestResult {
    let output = Command::new(env!("CARGO_BIN_EXE_imperium-cli"))
        .arg("bogus")
        .output()?;
    assert!(!output.status.success());
    Ok(())
}
