//! Stdio admission proxy for a dedicated Chrome DevTools MCP. The server
//! owns Chrome, including idle close and relaunch. Never enumerate or signal
//! browsers: even an agent using this proxy can have a separate main browser.
mod relay;
mod slots;
#[cfg(test)]
mod tests;

use std::io;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(super) fn run(args: &[String]) -> u8 {
    match serve(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("headless-devtools: {error}");
            1
        }
    }
}

fn launch(args: &[String]) -> io::Result<(Command, Duration)> {
    let invalid = || {
        io::Error::other(
            "expected absolute chrome-devtools-mcp executable and optional idle seconds (1..86400)",
        )
    };
    let (path, seconds) = match args {
        [path] => (path, 300),
        [path, value] => (path, value.parse::<u64>().map_err(|_| invalid())?),
        _ => return Err(invalid()),
    };
    let path = Path::new(path);
    if !path.is_absolute()
        || !matches!(
            path.file_name().and_then(|v| v.to_str()),
            Some("chrome-devtools-mcp" | "chrome-devtools-mcp.js")
        )
        || !(1..=86400).contains(&seconds)
    {
        return Err(invalid());
    }
    let mut command = Command::new(path);
    command.args([
        "--headless",
        "--isolated",
        "--no-usage-statistics",
        "--idleTimeout",
        &format!("{seconds}s"),
    ]);
    Ok((command, Duration::from_secs(seconds)))
}

fn serve(args: &[String]) -> io::Result<()> {
    let (mut command, idle) = launch(args)?;
    let directory = super::host_directory()
        .ok_or_else(|| io::Error::other("missing host state"))?
        .join("headless");
    let mut slots = slots::Slots {
        directory,
        limit: slots::host_limit,
        // Allow time for the server to finish closing its browser.
        hold: idle + Duration::from_secs(6),
        lease: None,
        pending: Default::default(),
        deadline: None,
    };
    let mut child = {
        let _span = crate::phase_telemetry::span("mcp_headless_spawn");
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?
    };
    let outcome = relay::pump(&mut child, &mut slots);
    stop(&mut child)?;
    outcome
}

fn stop(child: &mut Child) -> io::Result<()> {
    let _span = crate::phase_telemetry::span("mcp_headless_stop");
    // EOF invokes the server's own graceful shutdown, including Chrome.
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(8);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
