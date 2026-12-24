//! The build run of a job.

use super::*;

impl<'a> Job<'a> {
    pub fn build<F, G>(
        &mut self,
        inputs: &MaterializedInputs,
        cancel: &AtomicBool,
        mut active: F,
    ) -> Result<(i32, artifact::Output), SupervisorError>
    where
        F: FnMut() -> Result<G, SupervisorError>,
    {
        let spec = inputs.snapshot().spec();
        let image = &spec.profile.build_image;
        let limits = spec.profile.build_limits;
        let source = self.input(
            image,
            "source",
            &inputs.source_dir(),
            &spec.candidate_source,
        )?;
        let mut mounts = BTreeMap::from([("/source".to_string(), (source, false))]);
        for (role, id) in [
            ("dependencies", spec.dependencies.as_deref()),
            ("configuration", spec.configuration.as_deref()),
        ] {
            if let Some(id) = id {
                let volume = self.input(image, role, &inputs.root().join(role), id)?;
                mounts.insert(format!("/{role}"), (volume, false));
            }
        }
        let output = self.volume("output", Some(limits.output_bytes))?;
        let guard_limits = ResourceLimits {
            timeout_ms: limits.timeout_ms + 120_000,
            memory_bytes: 32 * 1024 * 1024,
            output_bytes: limits.output_bytes,
            pids: 8,
        };
        let mut args = options(
            &format!("aethyme-{}-guardian", self.generation),
            image,
            guard_limits,
        );
        args.extend(strings(&[
            "--label",
            &format!("aethyme.local.generation={}", self.generation),
            "--mount",
            &format!("type=volume,source={output},target=/outputs,readonly,volume-nocopy"),
            image,
            "--signal=KILL",
            "--kill-after=1s",
            &format!("{}s", guard_limits.timeout_ms.div_ceil(1000)),
            "/bin/sleep",
            &guard_limits.timeout_ms.div_ceil(1000).to_string(),
        ]));
        let guard = self.create(&args)?;
        validate_container(
            &container(self.cli, &guard)?,
            image,
            guard_limits,
            &BTreeMap::from([("/outputs".into(), (output.clone(), false))]),
        )?;
        self.start(&guard, cancel, &mut active)?;
        mounts.insert("/outputs".into(), (output, true));
        let mut args = options(&format!("aethyme-{}-build", self.generation), image, limits);
        args.extend(strings(&[
            "--label",
            &format!("aethyme.local.generation={}", self.generation),
            "--workdir",
            "/source",
        ]));
        for (path, (volume, rw)) in &mounts {
            args.extend(strings(&[
                "--mount",
                &format!(
                    "type=volume,source={volume},target={path},volume-nocopy{}",
                    if *rw { "" } else { ",readonly" }
                ),
            ]));
        }
        args.extend(strings(&[
            image,
            "--signal=KILL",
            "--kill-after=1s",
            &format!("{}s", limits.timeout_ms.div_ceil(1000)),
            "/usr/bin/env",
            "-i",
        ]));
        for (key, value) in &spec.build.environment {
            args.push(format!("{key}={value}"));
        }
        args.push(spec.build.program.clone());
        args.extend(spec.build.arguments.clone());
        let id = self.create(&args)?;
        validate_container(&container(self.cli, &id)?, image, limits, &mounts)?;
        if cancel.load(Ordering::SeqCst) {
            return Err(SupervisorError::Cancelled);
        }
        let started = Instant::now();
        self.start(&id, cancel, &mut active)?;
        let state = loop {
            let value = container(self.cli, &id)?;
            if cancel.load(Ordering::SeqCst) {
                return Err(SupervisorError::Cancelled);
            }
            active()?;
            if started.elapsed() > Duration::from_millis(limits.timeout_ms) {
                return Err(SupervisorError::TimedOut);
            }
            if value["State"]["Running"] == false {
                break value["State"].clone();
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        // The builder's PID namespace has ended. Remove its only writable output
        // mount before copying via the separate read-only holder.
        if state["Pid"].as_u64() != Some(0) || state["Dead"] == true {
            return Err(SupervisorError::Inconclusive(
                "workload descendants not known stopped".into(),
            ));
        }
        if state["OOMKilled"] == true {
            return Err(SupervisorError::Infrastructure("workload OOM".into()));
        }
        let exit = state["ExitCode"]
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| SupervisorError::Inconclusive("missing exit status".into()))?;
        self.remove_container(&id, false)?;
        if let Some(run) = self.admission.run() {
            run.removed(crate::execution_resources::ObjectKind::Container, &id)?;
        }
        self.containers.retain(|v| v != &id);
        if exit != 0 {
            return Ok((
                exit,
                artifact::Output {
                    manifest: aethyme_contracts::experimental_v0::SourceSnapshot::new([])
                        .map_err(|e| SupervisorError::Inconclusive(e.to_string()))?,
                    files: BTreeMap::new(),
                },
            ));
        }
        let holder = container(self.cli, &guard)?;
        if holder["State"]["Running"] != true {
            return Err(SupervisorError::Infrastructure(
                "sealed output holder stopped".into(),
            ));
        }
        let tar = call(
            self.cli,
            &strings(&["cp", &format!("{guard}:/outputs/."), "-"]),
            limits.output_bytes + 32 * 1024 * 1024,
            Duration::from_secs(60),
        )?;
        if !tar.status.success() {
            return Err(SupervisorError::Infrastructure(
                "sealed output transfer failed".into(),
            ));
        }
        Ok((
            exit,
            artifact::read(
                tar.file.path(),
                limits.output_bytes,
                artifact::Purpose::Output,
            )?,
        ))
    }
}
