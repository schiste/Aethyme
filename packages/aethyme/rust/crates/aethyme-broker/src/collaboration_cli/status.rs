//! `collaboration status`.

use super::*;

pub(super) fn status(main_root: &Path) -> Result<Output, Failure> {
    let (setting, source) = setting(main_root);
    let mut value = json!({
        "schema": STATUS_SCHEMA,
        "config_source": source,
    });
    let mut text = String::new();
    let mut next = Vec::<String>::new();
    let project = match &setting {
        Setting::Off => {
            value["enabled"] = json!(false);
            value["policy"] = json!("off");
            text.push_str("collaboration: disabled (no [collaboration] capture policy)\n");
            next.push("`aethyme collab enroll` prints the section that enables it".into());
            None
        }
        Setting::Unsupported { code, detail } => {
            value["enabled"] = json!(false);
            value["policy"] = json!("unsupported");
            value["policy_error"] = json!({ "code": code, "detail": detail });
            text.push_str(&format!("collaboration: refused ({code}): {detail}\n"));
            next.push("fix [collaboration] in .aethyme/config.toml".into());
            None
        }
        Setting::On {
            policy,
            project,
            ignored,
        } => {
            value["policy"] = json!(policy.as_str());
            if !ignored.is_empty() {
                value["ignored_settings"] = json!(ignored);
            }
            let project = match project {
                Ok(project) => {
                    value["enabled"] = json!(true);
                    value["project"] = json!(project.as_str());
                    text.push_str(&format!(
                        "collaboration: enabled ({} capture), project {}\n",
                        policy.as_str(),
                        project.as_str()
                    ));
                    Some(project.clone())
                }
                Err(problem) => {
                    value["enabled"] = json!(false);
                    value["policy_error"] = json!({ "code": "not_configured", "detail": problem });
                    text.push_str(&format!(
                        "collaboration: {} capture configured but not usable: {problem}\n",
                        policy.as_str()
                    ));
                    next.push("set [collaboration] project from `aethyme collab enroll`".into());
                    None
                }
            };
            if !ignored.is_empty() {
                text.push_str(&format!(
                    "  warning: ignored [collaboration] {} this binary does not implement: {}\n",
                    if ignored.len() == 1 {
                        "setting"
                    } else {
                        "settings"
                    },
                    ignored.join(", ")
                ));
            }
            project
        }
    };
    if let Some(source) = source {
        text.push_str(&format!("  config: {source} .aethyme/config.toml\n"));
    }
    fence_status(main_root, &mut value, &mut text, &mut next);
    if let Some(project) = project {
        state_status(main_root, &project, &mut value, &mut text, &mut next);
    }
    value["next_actions"] = json!(next);
    for action in &next {
        text.push_str(&format!("  next: {action}\n"));
    }
    Ok((value, text))
}

/// The required-capture fence on broker.db (#660), computed by
/// `broker status`'s own `collaboration_fence_state` on a read-only broker
/// snapshot, so looking never raises it. `pending` means the committed
/// config requires it and a writable broker command will raise it. A read
/// that fails is reported as unknown, never as "not raised".
fn fence_status(main_root: &Path, value: &mut Value, text: &mut String, next: &mut Vec<String>) {
    let read = crate::Broker::open_snapshot(main_root)
        .map_err(|error| ("broker_unavailable", error.to_string()))
        .and_then(|broker| {
            // Read once directly so a database error is reported, not taken
            // as "no fence". The committed config is rechecked by Open.
            crate::schema::collaboration_fence(broker.store_ref().connection())
                .map_err(|error| ("fence_unreadable", error.to_string()))?;
            Ok(broker.collaboration_fence_state(crate::broker::FenceTrigger::Open))
        });
    match read {
        Err((code, message)) => {
            value["collaboration_fence"] = Value::Null;
            value["collaboration_fence_error"] = json!({ "code": code, "message": message });
            text.push_str(&format!("  fence: unknown ({code}: {message})\n"));
        }
        Ok(fence) => {
            value["collaboration_fence"] = serde_json::to_value(&fence).unwrap_or(Value::Null);
            match fence {
                Some(fence)
                    if fence.state == "pending"
                        && fence.reason == crate::schema::COLLABORATION_FENCE_UNRESOLVED_REASON =>
                {
                    text.push_str(
                        "  fence: pending (the committed config cannot be resolved; older \
                         binaries can still open this repository until the policy is understood)\n",
                    );
                    next.push(
                        "resolve the committed repository config; if it requires capture, the next writable broker command will raise the compatibility fence"
                            .into(),
                    );
                }
                Some(fence) if fence.state == "pending" => {
                    text.push_str(
                        "  fence: pending (the committed config requires capture; older \
                         binaries can still open this repository until it is raised)\n",
                    );
                    next.push(
                        "run a writable broker command to raise the required-capture fence".into(),
                    );
                }
                Some(fence) => text.push_str(&format!(
                    "  fence: broker.db requires schema {} or newer ({}, {} config); older \
                     binaries cannot open this repository, and this does not lift if required \
                     capture is turned off\n",
                    fence.min_compatible_schema, fence.reason, fence.source
                )),
                None => {}
            }
        }
    }
}
