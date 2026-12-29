// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(12);
const MSG: &str = "hello-mcast";

struct Proc {
    child: Child,
    stdout: mpsc::Receiver<String>,
    stderr: mpsc::Receiver<String>,
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_host(args: &[&str]) -> Result<Proc, String> {
    let bin = env!("CARGO_BIN_EXE_mesh-host");
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {bin}: {e}"))?;
    let stdout = take_lines(child.stdout.take(), "stdout")?;
    let stderr = take_lines(child.stderr.take(), "stderr")?;
    Ok(Proc {
        child,
        stdout,
        stderr,
    })
}

fn take_lines(
    stream: Option<impl std::io::Read + Send + 'static>,
    what: &str,
) -> Result<mpsc::Receiver<String>, String> {
    let Some(stream) = stream else {
        return Err(format!("missing {what} pipe"));
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    Ok(rx)
}

fn wait_line(
    rx: &mpsc::Receiver<String>,
    needle: &str,
    timeout: Duration,
) -> Result<String, String> {
    let start = Instant::now();
    let mut acc = String::new();
    loop {
        if start.elapsed() > timeout {
            return Err(format!("timeout looking for {needle}, got: {acc}"));
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                acc.push_str(&line);
                acc.push('\n');
                if line.contains(needle) {
                    return Ok(line);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(format!("pipe closed looking for {needle}, got: {acc}"));
            }
        }
    }
}

fn drain(rx: &mpsc::Receiver<String>) -> String {
    let mut acc = String::new();
    while let Ok(line) = rx.try_recv() {
        acc.push_str(&line);
        acc.push('\n');
    }
    acc
}

fn group_port() -> u16 {
    let pid = std::process::id() as u16;
    20_000u16.saturating_add(pid % 10_000).max(20_001)
}

#[test]
fn multicast_delivers_and_filters_self_echo() -> Result<(), String> {
    let port = group_port();
    let group = format!("239.0.0.69:{port}");
    let mut b = spawn_host(&[
        "--node-num",
        "20",
        "--group",
        &group,
        "--channel",
        "LongFast",
        "--psk",
        "AQ==",
        "--listen",
    ])?;
    let mut a = spawn_host(&[
        "--node-num",
        "10",
        "--group",
        &group,
        "--channel",
        "LongFast",
        "--psk",
        "AQ==",
        "--send",
        MSG,
        "--listen",
    ])?;

    wait_line(&b.stderr, "bound ", Duration::from_secs(5))?;
    wait_line(&a.stderr, "bound ", Duration::from_secs(5))?;

    let line = match wait_line(&b.stdout, &format!("\"text\":\"{MSG}\""), TIMEOUT) {
        Ok(line) => line,
        Err(e) => {
            return Err(format!(
                "{e}\nA stderr:\n{}\nB stderr:\n{}",
                drain(&a.stderr),
                drain(&b.stderr)
            ));
        }
    };
    if !line.contains("\"from\":10") {
        return Err(format!("B rx missing from=10: {line}"));
    }

    std::thread::sleep(Duration::from_millis(300));
    let a_out = drain(&a.stdout);
    if a_out.contains(&format!("\"text\":\"{MSG}\"")) {
        return Err(format!("A delivered self-echo: {a_out}"));
    }

    let _ = a.child.kill();
    let _ = b.child.kill();
    Ok(())
}
