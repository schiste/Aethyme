//! Rendering a report into the issue form.

use super::*;

/// Render one captured report through one `.github/ISSUE_TEMPLATE/*.yml`
/// form. Both selectors are confined to their repository-owned directories.
pub fn render_issue_form(
    main_root: &Path,
    report_requested: &Path,
    form_requested: &Path,
) -> Result<IssueFormRenderResult, ReportCaptureError> {
    let inspection = show_report(main_root, report_requested)?;
    let (form_relative, form) = read_issue_form(main_root, form_requested)?;
    let mut markdown = String::new();
    let mut fields = Vec::with_capacity(form.body.len());
    let mut missing_required = Vec::new();

    for (index, item) in form.body.iter().enumerate() {
        let kind = field_kind(&item.item_type);
        if kind == IssueFormFieldKind::Markdown {
            if let Some(value) = item.attributes.value.as_deref() {
                append_static_markdown(&mut markdown, value);
            }
            fields.push(IssueFormRenderedField {
                id: item.id.clone(),
                label: item.attributes.label.clone(),
                kind,
                required: false,
                status: IssueFormFieldStatus::Static,
            });
            continue;
        }

        let id = item.id.as_deref().unwrap_or("");
        let label = item
            .attributes
            .label
            .as_deref()
            .or(item.id.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Unnamed field {}", index + 1));
        let required = item.validations.required
            || item
                .attributes
                .options
                .iter()
                .any(IssueFormOption::required);
        let mapped = mapped_value(id, kind, item, &inspection);
        let status = if mapped.is_some() {
            IssueFormFieldStatus::Mapped
        } else {
            IssueFormFieldStatus::Unfilled
        };

        writeln!(markdown, "## {label}\n").expect("writing to String cannot fail");
        match mapped {
            Some(value) => append_answer(&mut markdown, &value, item.attributes.render.as_deref()),
            None => append_unfilled(&mut markdown, id, kind),
        }

        if required && status == IssueFormFieldStatus::Unfilled {
            missing_required.push(if id.is_empty() {
                label.clone()
            } else {
                id.to_string()
            });
        }
        fields.push(IssueFormRenderedField {
            id: item.id.clone(),
            label: Some(label),
            kind,
            required,
            status,
        });
    }

    Ok(IssueFormRenderResult {
        schema_version: ISSUE_FORM_RENDER_SCHEMA_VERSION,
        report_path: inspection.summary.path,
        report_digest: inspection.summary.digest,
        form_path: form_relative,
        form_name: form.name,
        issue_title: format!("{}{}", form.title, inspection.report.title),
        valid: missing_required.is_empty(),
        missing_required,
        fields,
        markdown: markdown.trim_end().to_string() + "\n",
    })
}
