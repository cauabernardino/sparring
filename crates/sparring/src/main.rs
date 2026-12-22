//! `sparring run`: plays scenarios against the clients that connect to them,
//! prints a summary and exits with 0 (passed), 1 (failed) or 2 (bad input).

use std::{
    collections::HashMap, io::IsTerminal, net::IpAddr, path::PathBuf, process::ExitCode,
    time::Duration,
};

use clap::{ArgAction, Args, Parser, Subcommand};
use sparring_core::{Report, Run, Scenario, StopHandle, parse_duration};
use tracing::{info, level_filters::LevelFilter, warn};

#[derive(Parser)]
#[command(
    name = "sparring",
    version,
    about = "A sparring partner for network clients"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Play scenarios against the clients that connect to them
    Run(RunArgs),
}

#[derive(Args)]
struct RunArgs {
    /// Scenario files, one scenario each
    #[arg(required = true, value_name = "SCENARIO")]
    scenarios: Vec<PathBuf>,

    /// Fixed port for a scenario (repeatable); others get a free port
    #[arg(long = "port", value_name = "NAME=PORT", value_parser = parse_port)]
    ports: Vec<(String, u16)>,

    /// Local IP address every scenario listens on
    #[arg(long, env = "SPARRING_HOST", default_value = "127.0.0.1")]
    host: IpAddr,

    /// How long the run may take, e.g. 30s or 2m
    #[arg(long, default_value = "60s", value_parser = parse_timeout)]
    timeout: Duration,

    /// Write a JUnit report to this file
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,

    /// More logging: -v for debug, -vv for trace
    #[arg(short, long, action = ArgAction::Count)]
    verbose: u8,
}

/// Exit code for bad input: unreadable or invalid scenarios, bad flags, bind failures.
const BAD_INPUT: u8 = 2;

fn main() -> ExitCode {
    let Command::Run(args) = Cli::parse().command;
    init_logging(args.verbose);

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("cannot start: {err}");
            return ExitCode::from(BAD_INPUT);
        }
    };
    match runtime.block_on(run(args)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(BAD_INPUT)
        }
    }
}

/// Returns whether the run passed, or a message for bad input.
async fn run(args: RunArgs) -> Result<bool, String> {
    let scenarios = load(&args.scenarios)?;
    let mut ports = port_overrides(&args.ports, &scenarios)?;

    let mut builder = Run::builder().host(args.host).timeout(args.timeout);
    for scenario in scenarios {
        for warning in scenario.warnings() {
            eprintln!("warning: {warning}");
        }
        let port = scenario.name().and_then(|name| ports.remove(name));
        builder = match port {
            Some(port) => builder.scenario_on(scenario, port),
            None => builder.scenario(scenario),
        }
        .map_err(|err| err.to_string())?;
    }
    let run = builder.start().await.map_err(|err| err.to_string())?;
    for (name, addr) in run.addresses() {
        println!("{name} listening on {addr}");
    }

    tokio::spawn(stop_on_signal(run.stop_handle()));
    let report = run.finished().await;
    print!("{report}");
    if args.verbose > 0 {
        print_session_traffic(&report);
    }

    if let Some(path) = &args.report {
        write_junit(&report, path)?;
    }
    Ok(report.passed())
}

/// What the FIX session handled by itself, per connection.
fn print_session_traffic(report: &Report) {
    for scenario in &report.scenarios {
        for connection in &scenario.connections {
            if connection.session.is_empty() {
                continue;
            }
            println!(
                "{} connection {} session traffic:",
                scenario.name, connection.number
            );
            for message in &connection.session {
                println!("  {:.3}s {message}", message.started.as_secs_f64());
            }
        }
    }
}

/// Loads every file, reporting all of their errors rather than the first.
fn load(paths: &[PathBuf]) -> Result<Vec<Scenario>, String> {
    let mut scenarios = Vec::new();
    let mut errors = Vec::new();
    for path in paths {
        match Scenario::from_file(path) {
            Ok(scenario) => scenarios.push(scenario),
            Err(err) => errors.push(err.to_string()),
        }
    }
    if errors.is_empty() {
        Ok(scenarios)
    } else {
        Err(errors.join("\n"))
    }
}

fn port_overrides(
    ports: &[(String, u16)],
    scenarios: &[Scenario],
) -> Result<HashMap<String, u16>, String> {
    let names: Vec<&str> = scenarios.iter().filter_map(Scenario::name).collect();
    let mut overrides = HashMap::new();
    for (name, port) in ports {
        if !names.contains(&name.as_str()) {
            return Err(format!(
                "--port {name}={port}: no scenario is named '{name}' (scenarios: {})",
                names.join(", ")
            ));
        }
        if overrides.insert(name.clone(), *port).is_some() {
            return Err(format!("--port is given twice for '{name}'"));
        }
    }
    Ok(overrides)
}

fn write_junit(report: &Report, path: &PathBuf) -> Result<(), String> {
    report
        .write_junit(path)
        .map_err(|err| format!("cannot write the report to {}: {err}", path.display()))?;
    info!("JUnit report written to {}", path.display());
    Ok(())
}

/// Ctrl-C, or SIGTERM on Unix (what `kill`, `timeout`, Docker and CI runners send).
async fn stop_on_signal(stop: StopHandle) {
    if interrupted().await {
        info!("stopping the run");
        stop.stop();
    }
}

/// Resolves to `true` on a stop signal, or `false` if no signal can be listened to.
async fn interrupted() -> bool {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                result = tokio::signal::ctrl_c() => result.is_ok(),
                _ = terminate.recv() => true,
            },
            Err(err) => {
                warn!("cannot listen for SIGTERM, only Ctrl-C stops the run: {err}");
                tokio::signal::ctrl_c().await.is_ok()
            }
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.is_ok()
    }
}

fn init_logging(verbose: u8) {
    let level = match verbose {
        0 => LevelFilter::INFO,
        1 => LevelFilter::DEBUG,
        _ => LevelFilter::TRACE,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .init();
}

fn parse_port(text: &str) -> Result<(String, u16), String> {
    let (name, port) = text
        .split_once('=')
        .ok_or_else(|| format!("expected NAME=PORT, got '{text}'"))?;
    let port = port
        .parse()
        .map_err(|_| format!("'{port}' is not a port number (0-65535)"))?;
    Ok((name.to_owned(), port))
}

fn parse_timeout(text: &str) -> Result<Duration, String> {
    match parse_duration(text) {
        Ok(timeout) if timeout.is_zero() => Err("the timeout must be greater than zero".to_owned()),
        Ok(timeout) => Ok(timeout),
        Err(err) => Err(err.to_string()),
    }
}
