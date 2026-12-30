use super::measure::{MARKS_ENV, Measured, measure};

fn run(script: &str) -> Measured {
    let command = ["/bin/sh", "-c", script].map(str::to_owned);
    measure(&command, Some("test")).unwrap()
}

#[test]
fn a_measured_command_keeps_its_exit_status_and_counts_its_children() {
    let measured = run("sh -c 'i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done'; exit 3");
    let found = measured.measurement;
    assert_eq!((measured.status.code(), found.exit_code), (Some(3), 3));
    assert_eq!(found.label, "test");
    assert!(found.cpu_ms >= 50, "{found:?}");
    assert!(found.phases.is_empty());
    #[cfg(target_os = "macos")]
    assert!(found.peak_mib.is_some(), "{found:?}");
}

#[test]
fn a_mark_starts_a_phase() {
    let marks = MARKS_ENV;
    let found = run(&format!(
        "echo load >> \"${marks}\"; sleep 0.6; echo save >> \"${marks}\"; sleep 0.2"
    ))
    .measurement;
    let names: Vec<&str> = found.phases.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["load", "save"]);
    assert!(
        found.phases[0].wall_ms > found.phases[1].wall_ms,
        "{found:?}"
    );
    let sum: u64 = found.phases.iter().map(|phase| phase.wall_ms).sum();
    assert!(sum <= found.wall_ms, "{found:?}");
}

#[test]
fn a_missing_program_is_an_error() {
    assert!(measure(&["/no/such/program".to_owned()], None).is_err());
}
