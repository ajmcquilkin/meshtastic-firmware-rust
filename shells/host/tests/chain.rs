// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests.
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TIMEOUT: Duration = Duration::from_secs(12);
const MSG: &str = "hello-chain";

struct TmpDir(PathBuf);

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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

fn unique_dir() -> Result<TmpDir, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mesh-host-chain-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("mkdir: {e}"))?;
    Ok(TmpDir(dir))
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

fn wait_file(path: &Path, timeout: Duration) -> Result<String, String> {
    let start = Instant::now();
    loop {
        if let Ok(s) = std::fs::read_to_string(path) {
            let t = s.trim();
            if !t.is_empty() {
                return Ok(t.to_string());
            }
        }
        if start.elapsed() > timeout {
            return Err(format!("timeout waiting for {}", path.display()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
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

#[test]
fn three_process_chain_relays_encrypted_longfast_text() -> Result<(), String> {
    let tmp = unique_dir()?;
    let a_bind = tmp.0.join("a.bind");
    let b_bind = tmp.0.join("b.bind");
    let c_bind = tmp.0.join("c.bind");
    let a_s = a_bind.to_str().ok_or("a.bind utf8")?;
    let b_s = b_bind.to_str().ok_or("b.bind utf8")?;
    let c_s = c_bind.to_str().ok_or("c.bind utf8")?;

    let common = [
        "--bind",
        "127.0.0.1:0",
        "--channel",
        "LongFast",
        "--psk",
        "AQ==",
        "--snr",
        "-8",
        "--listen",
    ];

    let mut c = spawn_host(&[
        "--node-num",
        "30",
        "--write-bind",
        c_s,
        "--peer-file",
        b_s,
        common[0],
        common[1],
        common[2],
        common[3],
        common[4],
        common[5],
        common[6],
        common[7],
        common[8],
    ])?;
    let mut b = spawn_host(&[
        "--node-num",
        "20",
        "--write-bind",
        b_s,
        "--peer-file",
        a_s,
        "--peer-file",
        c_s,
        common[0],
        common[1],
        common[2],
        common[3],
        common[4],
        common[5],
        common[6],
        common[7],
        common[8],
    ])?;
    let mut a = spawn_host(&[
        "--node-num",
        "10",
        "--write-bind",
        a_s,
        "--peer-file",
        b_s,
        "--send",
        MSG,
        common[0],
        common[1],
        common[2],
        common[3],
        common[4],
        common[5],
        common[6],
        common[7],
        common[8],
    ])?;

    wait_file(&a_bind, Duration::from_secs(5))?;
    wait_file(&b_bind, Duration::from_secs(5))?;
    wait_file(&c_bind, Duration::from_secs(5))?;

    let line = match wait_line(&c.stdout, &format!("\"text\":\"{MSG}\""), TIMEOUT) {
        Ok(line) => line,
        Err(e) => {
            return Err(format!(
                "{e}\nA stderr:\n{}\nB stderr:\n{}\nC stderr:\n{}",
                drain(&a.stderr),
                drain(&b.stderr),
                drain(&c.stderr)
            ));
        }
    };
    if !line.contains("\"from\":10") {
        return Err(format!("C rx missing from=10: {line}"));
    }
    if !line.contains("\"event\":\"rx\"") {
        return Err(format!("C rx missing event: {line}"));
    }

    let leaked = drain(&c.stdout);
    if leaked.contains(&format!("\"text\":\"{MSG}\"")) {
        return Err(format!(
            "C delivered the text more than once: {line}\n{leaked}"
        ));
    }

    let _ = a.child.kill();
    let _ = b.child.kill();
    let _ = c.child.kill();
    Ok(())
}
