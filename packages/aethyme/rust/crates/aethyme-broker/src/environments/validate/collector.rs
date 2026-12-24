//! Rendering and collecting diagnostics.

use super::{Collector, Diagnostic};

impl Diagnostic {
    /// One line for human output: `file:line:col: [profile/component] field: message (fix)`.
    pub fn render(&self) -> String {
        let mut location = self.file.clone();
        if let (Some(line), Some(column)) = (self.line, self.column) {
            location.push_str(&format!(":{line}:{column}"));
        }
        let mut scope = Vec::new();
        if let Some(profile) = &self.profile {
            scope.push(format!("profile {profile}"));
        }
        if let Some(component) = &self.component {
            scope.push(format!("component {component}"));
        }
        if let Some(field) = &self.field {
            scope.push(format!("field {field}"));
        }
        let scope = if scope.is_empty() {
            String::new()
        } else {
            format!(" [{}]", scope.join(", "))
        };
        format!(
            "{location}:{scope} {} ({}); fix: {}",
            self.message, self.code, self.fix
        )
    }
}

impl Collector<'_> {
    pub(super) fn push(
        &mut self,
        code: &'static str,
        profile: Option<&str>,
        component: Option<&str>,
        field: Option<&str>,
        message: impl Into<String>,
        fix: impl Into<String>,
    ) {
        self.out.push(Diagnostic {
            code,
            file: self.file.to_string(),
            line: None,
            column: None,
            profile: profile.map(str::to_string),
            component: component.map(str::to_string),
            field: field.map(str::to_string),
            message: message.into(),
            fix: fix.into(),
        });
    }
}
