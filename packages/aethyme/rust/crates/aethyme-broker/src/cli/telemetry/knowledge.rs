//! The Unix CLI joins the existing registered repository log, with no broker DB open.
use super::{append_command_metric, process_cpu_ms, with_spans};
use crate::phase_telemetry::{self, Recorder};
use aethyme_engine::knowledge_service::{self, Observer};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Instant;

pub fn run_knowledge(args: &[String]) -> u8 {
    // Measured wherever the repository turned knowledge on, unless the variable
    // says otherwise. While only the variable counted, a repository that used
    // the setting recorded nothing.
    if !std::env::current_dir()
        .is_ok_and(|root| knowledge_service::switch::on("AETHYME_KNOWLEDGE_M0", &root))
    {
        return knowledge_service::run(args);
    }
    let started = Instant::now();
    let spans = Recorder::default();
    let main = {
        let _installed = phase_telemetry::install(spans.clone());
        let _span = phase_telemetry::span("engine_metric_enrollment");
        std::env::current_dir()
            .ok()
            .and_then(|root| crate::GitRepo::discover(&root).ok())
            .and_then(|repo| {
                let dir = repo.git_common_dir().ok()?;
                crate::store::repository_identity::read_repository_uuid_marker(&dir).ok()??;
                dir.parent().map(Path::to_path_buf)
            })
    };
    let Some(main) = main else {
        return knowledge_service::run(args);
    };
    let label = match args.first().map(String::as_str) {
        Some("brief") => "knowledge.brief",
        Some("request") => "knowledge.request",
        Some("mcp") => "knowledge.mcp",
        Some("html") => "knowledge.html",
        Some("enroll") => "knowledge.enroll",
        Some("curate") => "knowledge.curate",
        Some("coverage") => "knowledge.coverage",
        Some("publish") => "knowledge.publish",
        Some("ask") => "knowledge.ask",
        Some("approve") => "knowledge.approve",
        Some("reject") => "knowledge.reject",
        Some("apply") => "knowledge.apply",
        Some("editorial") => "knowledge.editorial",
        Some("mint-id") => "knowledge.mint-id",
        _ => "knowledge.invalid",
    };
    let mut observer = Metrics {
        main: &main,
        label,
        active: Some((started, spans, None)),
    };
    knowledge_service::observed(args, &main, &mut observer)
}

struct Metrics<'a> {
    main: &'a Path,
    label: &'static str,
    active: Option<(Instant, Recorder, Option<Value>)>,
}
impl Observer for Metrics<'_> {
    fn begin(&mut self) {
        drop(aethyme_engine::phase_spans::take());
        if self.label == "knowledge.mcp" {
            self.active = Some((Instant::now(), Recorder::default(), process_cpu_ms()));
        }
    }

    fn finish(&mut self, exit: u8, bytes: usize, sample: Option<Value>) {
        let Some((started, spans, baseline)) = self.active.take() else {
            return;
        };
        let _installed = phase_telemetry::install(spans.clone());
        for (name, elapsed) in aethyme_engine::phase_spans::take() {
            phase_telemetry::add(name, elapsed);
        }
        let ended = Instant::now();
        let mut fields = with_spans(Default::default(), &spans);
        let sample=sample.unwrap_or_else(||json!({"schema_version":1,"operation":"transport","status":if exit==0 {"ok"}else{"invalid"}}));
        fields.insert("knowledge_request".into(), sample);
        if let Some(mut cpu) = process_cpu_ms() {
            if let Some(before) = baseline {
                for key in ["user", "system", "children_user", "children_system"] {
                    cpu[key] = json!(
                        cpu[key]
                            .as_u64()
                            .unwrap_or_default()
                            .saturating_sub(before[key].as_u64().unwrap_or_default())
                    );
                }
            }
            fields.insert("cpu_ms".into(), cpu);
        }
        if let Some(bytes) = peak_rss() {
            fields.insert("peak_rss_bytes".into(), json!(bytes));
        }
        append_command_metric(
            self.main,
            self.label,
            (ended - started).as_millis() as i64,
            exit,
            bytes as u64,
            None,
            spans.attribution(started, ended),
            fields,
        );
    }
}

pub(super) fn peak_rss() -> Option<u64> {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return None;
    }
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage initialises the record on success. Never read a failed result.
    let rss = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        usage.assume_init().ru_maxrss
    };
    u64::try_from(rss)
        .ok()?
        .checked_mul(if cfg!(target_os = "macos") { 1 } else { 1024 })
}
