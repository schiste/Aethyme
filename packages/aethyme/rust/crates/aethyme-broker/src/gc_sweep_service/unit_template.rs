//! Rendering the scheduler unit.

use super::*;

pub(super) fn render_unit(plan: &Plan) -> io::Result<String> {
    render_unit_with(plan, UnitTemplate::Current)
}

/// The unit templates an installed plan may carry. A unit is only ever
/// rewritten by a refresh, and a self-update refreshes from the process
/// being replaced, so the units on disk lag the running template: a
/// template change must keep the one it replaces here, or every installed
/// service stops verifying (0.8.253 added `PATH` without this, and every
/// tick, status and refresh then refused the units 0.8.251 had written).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UnitTemplate {
    /// Sets `PATH` (0.8.252 and later).
    Current,
    /// No `PATH`: launchd's bare default (through 0.8.251).
    WithoutPath,
}

pub(super) const UNIT_TEMPLATES: [UnitTemplate; 2] =
    [UnitTemplate::Current, UnitTemplate::WithoutPath];

/// Which known template rendered the plan's unit, if any.
pub(super) fn unit_template(plan: &Plan) -> io::Result<Option<UnitTemplate>> {
    for template in UNIT_TEMPLATES {
        if render_unit_with(plan, template)? == plan.unit {
            return Ok(Some(template));
        }
    }
    Ok(None)
}

/// Whether the plan's unit was rendered by an earlier template: the plan
/// verifies, but a refresh should re-render it.
pub(super) fn unit_template_outdated(plan: &Plan) -> bool {
    matches!(unit_template(plan), Ok(Some(template)) if template != UnitTemplate::Current)
}

pub(super) fn render_unit_with(plan: &Plan, template: UnitTemplate) -> io::Result<String> {
    let path = match template {
        UnitTemplate::Current => format!("<key>PATH</key><string>{SERVICE_PATH}</string>"),
        UnitTemplate::WithoutPath => String::new(),
    };
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict>\n<key>Label</key><string>{}</string>\n<key>ProgramArguments</key><array><string>{}</string><string>broker</string><string>gc</string><string>sweep</string><string>--json</string></array>\n<key>WorkingDirectory</key><string>{}</string>\n<key>EnvironmentVariables</key><dict><key>HOME</key><string>{}</string><key>{SERVICE_ENV_UUID}</key><string>{}</string><key>{SERVICE_ENV_GENERATION}</key><string>{}</string>{path}</dict>\n<key>StartInterval</key><integer>{SERVICE_INTERVAL_SECONDS}</integer>\n<key>RunAtLoad</key><false/>\n<key>StandardOutPath</key><string>/dev/null</string>\n<key>StandardErrorPath</key><string>/dev/null</string>\n</dict></plist>\n",
        xml(&plan.label)?,
        xml(text(&plan.router)?)?,
        xml(text(&plan.repository)?)?,
        xml(text(&plan.home)?)?,
        xml(&plan.repository_uuid)?,
        xml(&plan.generation)?,
    ))
}
