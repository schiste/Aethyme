//! Checks on one component.

use super::{Collector, declared_engine, valid_env_name, validate_health, validate_paths};
use crate::environments::spec::{ComponentSpec, EnvironmentsFile, ProfileSpec, Runtime};
use globset::Glob;

pub(super) fn validate_component(
    c: &mut Collector<'_>,
    file: &EnvironmentsFile,
    profile: &ProfileSpec,
    component: &ComponentSpec,
) {
    let p = Some(profile.name.as_str());
    let n = Some(component.name.as_str());
    let runtime = component.runtime.as_str();
    let forbid = |c: &mut Collector<'_>, field: &str, present: bool| {
        if present {
            c.push(
                "field_not_supported",
                p,
                n,
                Some(field),
                format!("{field} is not used by the {runtime} runtime"),
                format!("remove {field}"),
            );
        }
    };
    let require = |c: &mut Collector<'_>, field: &str, present: bool| {
        if !present {
            c.push(
                "missing_field",
                p,
                n,
                Some(field),
                format!("the {runtime} runtime needs {field}"),
                format!("set {field}"),
            );
        }
    };
    if component.runtime != Runtime::Static {
        forbid(c, "spa_fallback", component.spa_fallback);
    }
    match component.runtime {
        Runtime::Process => {
            require(c, "start", component.start.is_some());
            forbid(c, "file", component.file.is_some());
            forbid(c, "services", !component.services.is_empty());
            forbid(c, "image", component.image.is_some());
            forbid(c, "args", !component.args.is_empty());
            forbid(c, "container_port", component.container_port.is_some());
            forbid(c, "engine", component.engine.is_some());
            forbid(c, "serve_dir", component.serve_dir.is_some());
        }
        Runtime::Compose => {
            require(c, "file", component.file.is_some());
            forbid(c, "start", component.start.is_some());
            forbid(c, "stop", component.stop.is_some());
            forbid(c, "image", component.image.is_some());
            forbid(c, "args", !component.args.is_empty());
            forbid(c, "container_port", component.container_port.is_some());
            forbid(c, "serve_dir", component.serve_dir.is_some());
            if let Some(engine) = declared_engine(file, component)
                && !engine.supports_compose()
            {
                c.push(
                    "engine_without_compose",
                    p,
                    n,
                    Some("engine"),
                    format!("the {} engine has no compose support", engine.as_str()),
                    "use runtime = \"container\" per service, or engine = \"docker\" / \"podman\"",
                );
            }
        }
        Runtime::Container => {
            require(c, "image", component.image.is_some());
            forbid(c, "start", component.start.is_some());
            forbid(c, "stop", component.stop.is_some());
            forbid(c, "file", component.file.is_some());
            forbid(c, "services", !component.services.is_empty());
            forbid(c, "serve_dir", component.serve_dir.is_some());
            if component.listen {
                require(c, "container_port", component.container_port.is_some());
            } else {
                forbid(c, "container_port", component.container_port.is_some());
            }
        }
        Runtime::Static => {
            require(c, "serve_dir", component.serve_dir.is_some());
            for (field, present) in [
                ("start", component.start.is_some()),
                ("stop", component.stop.is_some()),
                ("file", component.file.is_some()),
                ("services", !component.services.is_empty()),
                ("image", component.image.is_some()),
                ("args", !component.args.is_empty()),
                ("container_port", component.container_port.is_some()),
                ("engine", component.engine.is_some()),
                ("health", component.health.is_some()),
                ("activity_probe", component.activity_probe.is_some()),
            ] {
                forbid(c, field, present);
            }
            if component.listen {
                c.push(
                    "field_not_supported",
                    p,
                    n,
                    Some("listen"),
                    "static components are served by the environment proxy and do not listen",
                    "remove listen",
                );
            }
        }
        Runtime::Hooks => {
            if component.provision.is_none() && component.destroy.is_none() {
                c.push(
                    "missing_field",
                    p,
                    n,
                    Some("provision"),
                    "a hooks component needs provision or destroy",
                    "set provision and destroy",
                );
            }
            if component.provision.is_some() && component.destroy.is_none() {
                c.push(
                    "missing_destroy",
                    p,
                    n,
                    Some("destroy"),
                    "provisioned resources need a destroy command or they leak",
                    "set destroy",
                );
            }
            for (field, present) in [
                ("start", component.start.is_some()),
                ("stop", component.stop.is_some()),
                ("file", component.file.is_some()),
                ("services", !component.services.is_empty()),
                ("image", component.image.is_some()),
                ("args", !component.args.is_empty()),
                ("container_port", component.container_port.is_some()),
                ("engine", component.engine.is_some()),
                ("serve_dir", component.serve_dir.is_some()),
                ("listen", component.listen),
                ("route", component.route == Some(true)),
            ] {
                forbid(c, field, present);
            }
        }
    }
    if component.template.is_some() && component.template_destroy.is_none() {
        c.push(
            "missing_template_destroy",
            p,
            n,
            Some("template_destroy"),
            "templates live outside Aethyme's storage, so eviction needs a command to remove them",
            "set template_destroy",
        );
    }
    if component.template_destroy.is_some() && component.template.is_none() {
        c.push(
            "field_not_supported",
            p,
            n,
            Some("template_destroy"),
            "template_destroy without template",
            "set template or remove template_destroy",
        );
    }
    if component.routed() {
        if component.runtime != Runtime::Static && !component.listen {
            c.push(
                "route_without_listen",
                p,
                n,
                Some("route"),
                "a routed component must listen on a port",
                "set listen = true",
            );
        }
        if component.runtime != Runtime::Static && component.health.is_none() {
            c.push(
                "route_without_health",
                p,
                n,
                Some("health"),
                "a routed component needs a health check so wake knows when to forward",
                "set health = { http = \"/\" } or { tcp = true }",
            );
        }
    }
    validate_paths(c, profile, component);
    if let Some(health) = &component.health {
        validate_health(c, p, n, component, health);
    }
    for key in component.env.keys() {
        if !valid_env_name(key) {
            c.push(
                "invalid_env_name",
                p,
                n,
                Some(&format!("env.{key}")),
                "not a valid environment variable name",
                "use [A-Za-z_][A-Za-z0-9_]*",
            );
        } else if key.starts_with("AETHYME_") {
            c.push(
                "reserved_env_name",
                p,
                n,
                Some(&format!("env.{key}")),
                "AETHYME_* variables are set by Aethyme",
                "rename the variable",
            );
        }
    }
    for name in &component.pass_env {
        if !valid_env_name(name) {
            c.push(
                "invalid_env_name",
                p,
                n,
                Some("pass_env"),
                format!("{name:?} is not a valid environment variable name"),
                "use [A-Za-z_][A-Za-z0-9_]*",
            );
        }
    }
    if !component.enabled_by.is_empty() && !component.optional {
        c.push(
            "enabled_by_without_optional",
            p,
            n,
            Some("enabled_by"),
            "enabled_by only selects optional components",
            "add optional = true, or remove enabled_by",
        );
    }
    for pattern in &component.enabled_by {
        if let Err(error) = Glob::new(pattern) {
            c.push(
                "invalid_glob",
                p,
                n,
                Some("enabled_by"),
                format!("{pattern:?}: {error}"),
                "fix the glob syntax",
            );
        }
    }
    for pattern in component
        .cache_inputs
        .iter()
        .chain(&component.template_inputs)
    {
        if let Err(error) = Glob::new(pattern) {
            c.push(
                "invalid_glob",
                p,
                n,
                Some("cache_inputs"),
                format!("{pattern:?}: {error}"),
                "fix the glob syntax",
            );
        }
    }
    if component.entry_path.is_some()
        && (!component.listen || matches!(component.runtime, Runtime::Static | Runtime::Hooks))
    {
        c.push(
            "field_not_supported",
            p,
            n,
            Some("entry_path"),
            "entry_path requires a listening process, compose or container component",
            "set entry_path on a component with listen = true, or remove it",
        );
    }
    if let Some(entry_path) = component.entry_path.as_deref()
        && (!entry_path.starts_with('/')
            || entry_path
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '#'))
    {
        c.push(
            "invalid_path",
            p,
            n,
            Some("entry_path"),
            format!("entry_path {entry_path:?} must be a URL path starting with `/`"),
            "use a path such as \"/o/\"",
        );
    }
    for (field, value) in [
        ("build_output", component.build_output.as_deref()),
        ("serve_dir", component.serve_dir.as_deref()),
    ] {
        if let Some(value) = value
            && !super::super::cache::is_worktree_subdirectory(value)
        {
            c.push(
                "invalid_path",
                p,
                n,
                Some(field),
                format!("{field} {value:?} must be a subdirectory of the worktree"),
                "use a relative path without `.` or `..`, e.g. \"dist\"",
            );
        }
    }
    if component.template.is_some() && component.template_inputs.is_empty() {
        c.push(
            "missing_template_inputs",
            p,
            n,
            Some("template_inputs"),
            "a template without template_inputs would never be refreshed",
            "list the paths the template depends on, e.g. [\"db/migrations/**\"]",
        );
    }
    if component.build_output.is_some() && component.build.is_none() {
        c.push(
            "field_not_supported",
            p,
            n,
            Some("build_output"),
            "build_output without build",
            "set build or remove build_output",
        );
    }
    if !component.cache_inputs.is_empty() && component.build.is_none() {
        c.push(
            "field_not_supported",
            p,
            n,
            Some("cache_inputs"),
            "cache_inputs without build",
            "set build or remove cache_inputs",
        );
    }
    if !component.template_inputs.is_empty() && component.template.is_none() {
        c.push(
            "field_not_supported",
            p,
            n,
            Some("template_inputs"),
            "template_inputs without template",
            "set template or remove template_inputs",
        );
    }
    if component.hook_timeout_seconds == Some(0) {
        c.push(
            "invalid_hook_timeout",
            p,
            n,
            Some("hook_timeout_seconds"),
            "hook_timeout_seconds must be positive",
            "e.g. hook_timeout_seconds = 1800",
        );
    }
    if let Some(keep) = component.template_keep {
        if component.template.is_none() {
            c.push(
                "field_not_supported",
                p,
                n,
                Some("template_keep"),
                "template_keep without template",
                "set template or remove template_keep",
            );
        } else if keep == 0 {
            c.push(
                "invalid_template_keep",
                p,
                n,
                Some("template_keep"),
                "template_keep must be at least 1, or every new template would be evicted",
                "e.g. template_keep = 2",
            );
        }
    }
}
