//! Probing a component for health.

use super::{
    ComposeDriver, ContainerDriver, Driver, DriverContext, Health, HooksDriver, PROBE_TIMEOUT,
    ProcessDriver, StaticDriver,
};
use crate::environments::exec::{self};
use crate::environments::spec::{HealthSpec, Runtime};
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

pub fn driver_for(runtime: Runtime) -> Box<dyn Driver> {
    match runtime {
        Runtime::Process => Box::new(ProcessDriver),
        Runtime::Compose => Box::new(ComposeDriver),
        Runtime::Container => Box::new(ContainerDriver),
        Runtime::Static => Box::new(StaticDriver),
        Runtime::Hooks => Box::new(HooksDriver),
    }
}

/// Probe once. Without a declared health check, a started component is
/// healthy as soon as it is observed alive.
pub fn probe(ctx: &DriverContext<'_>) -> Health {
    let Some(spec) = &ctx.component.health else {
        return Health::Healthy;
    };
    probe_spec(ctx, spec)
}

fn probe_spec(ctx: &DriverContext<'_>, spec: &HealthSpec) -> Health {
    if let Some(text) = &spec.command {
        let mut command = exec::command(text, ctx.cwd(), &ctx.component.pass_env, &ctx.vars());
        return match crate::bounded_output::output_limited_in_owned_group(
            &mut command,
            PROBE_TIMEOUT.max(Duration::from_millis(spec.interval_ms)),
            64 * 1024,
        ) {
            Ok(crate::bounded_output::LimitedOutput::Completed(output))
                if output.status.success() =>
            {
                Health::Healthy
            }
            Ok(crate::bounded_output::LimitedOutput::Completed(output)) => {
                Health::NotYet(format!("health command exited {}", output.status))
            }
            Ok(_) => Health::NotYet("health command timed out".into()),
            Err(error) => Health::NotYet(format!("health command: {error}")),
        };
    }
    let Some(port) = ctx.port() else {
        return Health::NotYet("no port allocated for this component".into());
    };
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&address, PROBE_TIMEOUT) {
        Ok(stream) => stream,
        Err(error) => return Health::NotYet(format!("connect 127.0.0.1:{port}: {error}")),
    };
    let Some(path) = &spec.http else {
        return Health::Healthy;
    };
    probe_http(&mut stream, path, PROBE_TIMEOUT)
}

pub(in crate::environments) fn probe_http(
    stream: &mut TcpStream,
    path: &str,
    timeout: Duration,
) -> Health {
    if let Err(error) = stream.set_read_timeout(Some(timeout)) {
        return Health::NotYet(format!("set read timeout: {error}"));
    }
    if let Err(error) = stream.set_write_timeout(Some(timeout)) {
        return Health::NotYet(format!("set write timeout: {error}"));
    }
    let request = format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    if let Err(error) = stream.write_all(request.as_bytes()) {
        return Health::NotYet(format!("send: {error}"));
    }
    let mut head = [0u8; 64];
    let read = match stream.read(&mut head) {
        Ok(read) => read,
        Err(error) => return Health::NotYet(format!("read: {error}")),
    };
    let line = String::from_utf8_lossy(&head[..read]);
    match line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
    {
        Some(code) if (200..400).contains(&code) => Health::Healthy,
        Some(code) => Health::NotYet(format!("GET {path} answered {code}")),
        None => Health::NotYet(format!("GET {path}: no HTTP status line")),
    }
}
