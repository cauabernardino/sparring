//! The `sparring` binary end to end: exit codes, printed addresses, JUnit file.

// Tests may unwrap: a panic is the failure report (see AGENTS.md).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(test: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("sparring-cli-{test}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sparring() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sparring"));
    command.env_remove("SPARRING_HOST");
    command
}

/// Starts `sparring run` and waits for its "listening on" line.
fn spawn_run(args: &[&str]) -> (Child, String) {
    try_spawn_run(args).unwrap_or_else(|line| panic!("unexpected first line: {line:?}"))
}

/// Like `spawn_run`, but gives back the first line when it is not
/// "listening on", after the child has exited.
fn try_spawn_run(args: &[&str]) -> Result<(Child, String), String> {
    let mut child = sparring()
        .arg("run")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let Some((_, addr)) = line.trim().rsplit_once(" listening on ") else {
        child.wait().unwrap();
        return Err(line);
    };
    let addr = addr.to_owned();
    // Keep draining stdout so the child never blocks on a full pipe.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut stdout, &mut std::io::sink());
    });
    Ok((child, addr))
}

const PING: &str = "protocol: raw\nmessages: {ping: PING}\nactions: [recv: ping, send: ping]\n";

#[test]
fn passing_run_exits_0_and_writes_junit() {
    let dir = TempDir::new("pass");
    let scenario = dir.file("ping.yaml", PING);
    let junit = dir.0.join("junit.xml");

    let (mut child, addr) = spawn_run(&[
        path(&scenario),
        "--report",
        path(&junit),
        "--timeout",
        "10s",
    ]);
    let mut client = TcpStream::connect(&addr).unwrap();
    client.write_all(b"PING").unwrap();
    let mut reply = [0; 4];
    client.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"PING");

    assert_eq!(child.wait().unwrap().code(), Some(0));
    let xml = fs::read_to_string(&junit).unwrap();
    assert!(
        xml.contains("<testcase classname=\"ping\" name=\"#1 recv 'ping'\""),
        "{xml}"
    );
}

#[test]
fn failing_run_exits_1() {
    let dir = TempDir::new("fail");
    let scenario = dir.file("ping.yaml", PING);

    let (mut child, addr) = spawn_run(&[path(&scenario)]);
    TcpStream::connect(&addr)
        .unwrap()
        .write_all(b"PONG")
        .unwrap();

    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
fn fixed_ports_and_host() {
    let dir = TempDir::new("port");
    let scenario = dir.file("ping.yaml", PING);
    // A free port can be taken again between the probe and sparring's bind;
    // sparring then exits 2 without a "listening on" line, so try another.
    let (mut child, addr, port) = (0..5)
        .find_map(|_| {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let (child, addr) = try_spawn_run(&[
                path(&scenario),
                "--port",
                &format!("ping={port}"),
                "--host",
                "127.0.0.1",
                "--timeout",
                "300ms",
            ])
            .ok()?;
            Some((child, addr, port))
        })
        .expect("a free port within 5 tries");
    assert_eq!(addr, format!("127.0.0.1:{port}"));
    // Nobody connects: the run times out and fails.
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
fn host_comes_from_the_environment_unless_the_flag_is_given() {
    let dir = TempDir::new("host");
    let scenario = dir.file("ping.yaml", PING);
    let output_of = |args: &[&str]| {
        let output = sparring()
            .env("SPARRING_HOST", "0.0.0.0")
            .args(["run", path(&scenario), "--timeout", "100ms"])
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };

    let from_env = output_of(&[]);
    assert!(
        from_env.starts_with("ping listening on 0.0.0.0:"),
        "{from_env}"
    );
    let from_flag = output_of(&["--host", "127.0.0.1"]);
    assert!(
        from_flag.starts_with("ping listening on 127.0.0.1:"),
        "{from_flag}"
    );
}

#[test]
fn bad_input_exits_2() {
    let dir = TempDir::new("bad");
    let good = dir.file("ping.yaml", PING);
    let invalid = dir.file("broken.yaml", "protocol: raw\nactions:\n  - recieve: x\n");

    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec![path(&invalid)],
            "broken.yaml:3:5: unknown action 'recieve', did you mean 'recv'?",
        ),
        (
            vec![path(&good), "--port", "nope=1"],
            "no scenario is named 'nope'",
        ),
        (vec![path(&good), "--port", "ping"], "expected NAME=PORT"),
        (vec![path(&good), "--timeout", "5"], "needs a unit"),
        (vec![path(&good), "--timeout", "0s"], "greater than zero"),
        (
            vec![path(&good), "--host", "localhost"],
            "invalid IP address",
        ),
        (
            vec![path(&good), path(&good)],
            "two scenarios are named 'ping'",
        ),
        (vec!["missing.yaml"], "missing.yaml: cannot read the file"),
    ];
    for (args, expected) in cases {
        let output = sparring().arg("run").args(&args).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(
            stderr.contains(expected),
            "{args:?}: expected {expected:?} in {stderr}"
        );
    }
}

#[test]
fn version() {
    let output = sparring().arg("--version").output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("sparring {}", env!("CARGO_PKG_VERSION"))
    );
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}
