//! Exact-ID Docker commands. No workload path is used as a host destination.

use super::*;
use crate::execution_snapshot::ResourceLimits;
use std::collections::BTreeMap;
use std::process::{Command, Stdio};

mod client;
mod connection;
mod containers;
mod job;
mod job_build;
mod job_containers;
mod job_trial;
mod job_volumes;
mod probe;
mod recover;
mod responses;

use client::Client;
use client::call;
use client::call_raw;
use client::strings;
pub(super) use connection::Connection;
use containers::options;
use containers::validate_container;
pub(super) use job::Job;
use probe::container;
use probe::identity;
pub(super) use probe::image;
pub(super) use probe::probe;
use recover::inspect_owned;
pub(super) use recover::recover;
use responses::executable_digest;
use responses::json;
use responses::ok;

const RESPONSE_LIMIT: u64 = 1024 * 1024;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(15);

const POLICY: &str = "rootfs-ro;uid65534;caps-none;nnp;seccomp-builtin;network-none;private-pid-ipc-cgroup;cpu1;swap-none;pids-bounded;tmpfs-output-bounded;no-logs;no-healthcheck;env-clear;no-cache;timeout-pid1-v0";

#[cfg(test)]
mod tests {
    use super::*;
    fn limits() -> ResourceLimits {
        ResourceLimits {
            timeout_ms: 1000,
            memory_bytes: 64 * 1024 * 1024,
            output_bytes: 1024 * 1024,
            pids: 32,
        }
    }
    fn observed() -> serde_json::Value {
        serde_json::json!({"Image":"sha256:pinned", "Config":{"User":"65534:65534","Entrypoint":["/usr/bin/timeout"],"StopSignal":"SIGKILL","Healthcheck":{"Test":["NONE"]}},"HostConfig":{"NanoCpus":1000000000,"Init":false,"ShmSize":1048576,"ReadonlyRootfs":true,"Privileged":false,"NetworkMode":"none","PidMode":"","IpcMode":"private","CgroupnsMode":"private","Memory":67108864,"MemorySwap":67108864,"PidsLimit":32,"CapDrop":["ALL"],"CapAdd":null,"SecurityOpt":["no-new-privileges:true"],"LogConfig":{"Type":"none"},"RestartPolicy":{"Name":"no"},"Binds":null,"Devices":[],"PortBindings":{},"Tmpfs":{"/tmp":"rw,noexec,nosuid,nodev,size=16777216"}},"Mounts":[{"Type":"volume","Name":"exact-source","Destination":"/source","RW":false}]})
    }
    #[test]
    fn observed_policy_requires_every_control_and_the_exact_mount() {
        let expected = BTreeMap::from([("/source".into(), ("exact-source".into(), false))]);
        let good = observed();
        validate_container(&good, "sha256:pinned", limits(), &expected).unwrap();
        let mutations = [
            ("/Image", serde_json::json!("sha256:other")),
            ("/Config/User", serde_json::json!("0:0")),
            ("/Config/Entrypoint", serde_json::json!(["/bin/sh"])),
            ("/Config/StopSignal", serde_json::json!("SIGTERM")),
            (
                "/Config/Healthcheck/Test",
                serde_json::json!(["CMD", "injected"]),
            ),
            ("/HostConfig/NanoCpus", serde_json::json!(0)),
            ("/HostConfig/Init", serde_json::json!(true)),
            ("/HostConfig/ShmSize", serde_json::json!(67108864)),
            ("/HostConfig/ReadonlyRootfs", serde_json::json!(false)),
            ("/HostConfig/Privileged", serde_json::json!(true)),
            ("/HostConfig/NetworkMode", serde_json::json!("host")),
            ("/HostConfig/PidMode", serde_json::json!("host")),
            ("/HostConfig/IpcMode", serde_json::json!("host")),
            ("/HostConfig/CgroupnsMode", serde_json::json!("host")),
            ("/HostConfig/Memory", serde_json::json!(0)),
            ("/HostConfig/MemorySwap", serde_json::json!(-1)),
            ("/HostConfig/PidsLimit", serde_json::json!(0)),
            ("/HostConfig/CapDrop", serde_json::json!([])),
            ("/HostConfig/CapAdd", serde_json::json!(["SYS_ADMIN"])),
            (
                "/HostConfig/SecurityOpt",
                serde_json::json!(["no-new-privileges:true", "seccomp=unconfined"]),
            ),
            ("/HostConfig/LogConfig/Type", serde_json::json!("json-file")),
            (
                "/HostConfig/RestartPolicy/Name",
                serde_json::json!("always"),
            ),
            ("/HostConfig/Binds", serde_json::json!(["/host:/host"])),
            (
                "/HostConfig/Devices",
                serde_json::json!([{"PathOnHost":"/dev/sda"}]),
            ),
            (
                "/HostConfig/PortBindings",
                serde_json::json!({"80/tcp":[{"HostPort":"80"}]}),
            ),
            (
                "/HostConfig/Tmpfs",
                serde_json::json!({"/tmp":"rw,size=999999999"}),
            ),
            ("/Mounts/0/Name", serde_json::json!("other-source")),
            ("/Mounts/0/RW", serde_json::json!(true)),
            ("/Mounts/0/Type", serde_json::json!("bind")),
        ];
        for (path, value) in mutations {
            let mut bad = good.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(
                validate_container(&bad, "sha256:pinned", limits(), &expected).is_err(),
                "{path}"
            );
        }
        let mut extra = good.clone();
        extra["Mounts"].as_array_mut().unwrap().push(
            serde_json::json!({"Type":"volume","Name":"extra","Destination":"/extra","RW":true}),
        );
        assert!(validate_container(&extra, "sha256:pinned", limits(), &expected).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn revocation_waits_for_the_actual_dispatch_acknowledgement() {
        use crate::collaboration_state::{CollaborationRoot, ProjectKey};
        use crate::local_target::tests::Fixture;
        use std::os::unix::fs::PermissionsExt;
        use std::sync::mpsc;
        let mut f = Fixture::new();
        let owner = target::acquire_controller(&mut f.store, "dispatch-lock", "appointed").unwrap();
        let epoch = owner.authority_epoch().clone();
        let host = f._host.path().to_path_buf();
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("started");
        let release = temp.path().join("release");
        let cli = temp.path().join("docker-control");
        let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
        std::fs::write(&cli,format!("#!/bin/sh\nset -eu\ntest \"$3 $4\" = 'container start'\nprintf started > {}\nwhile test ! -f {}; do sleep 0.01; done\n",quote(&marker),quote(&release))).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (attempted_tx, attempted_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let freezing = std::thread::spawn(move || {
            let started = Instant::now();
            while !marker.is_file() {
                assert!(started.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut store = CollaborationStore::open(
                &CollaborationRoot::under_host_state(&host),
                &ProjectKey::parse("local-target-test").unwrap(),
                &[],
            )
            .unwrap();
            attempted_tx.send(()).unwrap();
            crate::local_authority::freeze(&mut store, &epoch, "test dispatch interleaving")
                .unwrap();
            done_tx.send(()).unwrap();
        });
        let controlling = std::thread::spawn(move || {
            attempted_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let blocked = done_rx.recv_timeout(Duration::from_millis(100));
            std::fs::write(release, b"allow acknowledged dispatch").unwrap();
            assert!(
                matches!(blocked, Err(mpsc::RecvTimeoutError::Timeout)),
                "freeze completed before dispatch acknowledgement"
            );
            done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });
        let connection = Connection {
            cli,
            endpoint: "unix:///trusted-test".into(),
        };
        let job = Job::new(
            &connection,
            "test-dispatch-only",
            crate::execution_resources::Admission::ProfileOnly,
        );
        job.start(&"a".repeat(64), &AtomicBool::new(false), || {
            Ok(target::authorize(&f.store, &owner)?)
        })
        .unwrap();
        controlling.join().unwrap();
        freezing.join().unwrap();
        assert!(target::authorize(&f.store, &owner).is_err());
    }
}
