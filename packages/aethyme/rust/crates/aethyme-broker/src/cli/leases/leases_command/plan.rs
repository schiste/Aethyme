//! What claiming paths would overlap, without claiming them.

use super::*;

pub(super) fn leases_plan(parsed: &Parsed, broker: &mut crate::Broker) -> Result<(), UsageError> {
    let paths = parsed.positional.get(1..).unwrap_or_default();
    if paths.is_empty() {
        return Err(UsageError::Message(
            "plan requires at least one path".into(),
        ));
    }
    let mut report = broker.plan_leases(paths, parsed.session)?;
    broker.attach_plan_changes(&mut report);
    let coverage = plan_coverage(broker, parsed.session, &report)?;
    if parsed.json {
        print_plan_json(&report, coverage, parsed.session)?;
    } else {
        render_lease_plan(&report, false)?;
        if let Some(coverage) = &coverage {
            render_lease_coverage(coverage);
        }
    }
    Ok(())
}

fn plan_coverage(
    broker: &mut crate::Broker,
    session: Option<i64>,
    report: &crate::LeasePlan,
) -> Result<Option<crate::leases::LeaseCoverageReport>, UsageError> {
    let coverage = if let Some(session_id) = session {
        let leases = broker.store().active_leases()?;
        let normalized_paths = report
            .paths
            .iter()
            .map(|path| path.path.clone())
            .collect::<Vec<_>>();
        Some(crate::leases::plan_lease_coverage(
            session_id,
            &normalized_paths,
            &leases,
            &crate::leases::LeaseIgnoreRules::load(broker.main_root()),
        ))
    } else {
        None
    };
    Ok(coverage)
}

fn print_plan_json(
    report: &crate::LeasePlan,
    coverage: Option<crate::leases::LeaseCoverageReport>,
    session: Option<i64>,
) -> Result<(), UsageError> {
    let mut value = serde_json::to_value(report)?;
    value
        .as_object_mut()
        .expect("lease plan is an object")
        .insert(
            "shared_edit_owners".into(),
            serde_json::to_value(shared_edit_owner_groups(report))?,
        );
    value
        .as_object_mut()
        .expect("lease plan is an object")
        .insert(
            "coordination_history".into(),
            serde_json::to_value(coordination_history_drilldown(session))?,
        );
    if let Some(coverage) = coverage {
        value
            .as_object_mut()
            .expect("lease plan is an object")
            .insert("coverage".into(), serde_json::to_value(coverage)?);
    }
    out!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}
