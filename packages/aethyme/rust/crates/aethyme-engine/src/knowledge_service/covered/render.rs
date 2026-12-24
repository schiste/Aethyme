//! The report as text, ending with one next step.
use super::*;

const GUIDE: &str = "the aethyme skill's references/knowledge.md";

pub(super) fn next_step(report: &Value) -> String {
    let area = report["uncovered_areas"][0]["path"].as_str();
    if report["source_files"] == 0 {
        "No tracked source files were found, so there is nothing to cover yet.".to_owned()
    } else if report["catalogue"]["records"] == 0 {
        format!(
            "Write a short note about `{}` and publish it, as {GUIDE} describes.",
            area.unwrap_or(".")
        )
    } else if let Some(area) = area {
        format!(
            "Tie a record to `{area}` in .aethyme/knowledge/delivery.json, writing its note first if none exists ({GUIDE})."
        )
    } else {
        "Every source file is covered. Refresh records when their sources change.".to_owned()
    }
}

pub(super) fn text(report: &Value) -> String {
    let n = |value: &Value| value.as_u64().unwrap_or_default();
    let share = |value: &Value| format!("{:.1}%", value.as_f64().unwrap_or_default());
    let history = &report["history"];
    let left = &report["left_out"];
    let unit = history["unit"].as_str().unwrap_or("commits");
    let mut lines = vec![
        format!(
            "Knowledge coverage: {} of {} tracked source files ({}), {} of {} lines ({}).",
            n(&report["covered_files"]),
            n(&report["source_files"]),
            share(&report["percent"]),
            n(&report["covered_lines"]),
            n(&report["source_lines"]),
            share(&report["percent_lines"])
        ),
        format!(
            "Catalogue: {} records, {} tied to paths. Reading is {}.",
            n(&report["catalogue"]["records"]),
            n(&report["catalogue"]["records_with_paths"]),
            if report["reading_enabled"] == true {
                "on"
            } else {
                "off"
            }
        ),
        format!(
            "Documents: {} of the {} one publish takes.",
            n(&report["documents"]["used"]),
            n(&report["documents"]["allowed"])
        ),
        format!(
            "Left out: {} tests, {} fixtures, {} generated, {} vendored, {} not code.",
            n(&left["tests"]),
            n(&left["fixtures"]),
            n(&left["generated"]),
            n(&left["vendored"]),
            n(&left["not_code"])
        ),
    ];
    lines.push(if history["available"] == true {
        format!(
            "Recent changes: {} of {} that touched source also touched a covered file ({}); read the last {} first-parent {unit}, limit {}.",
            n(&history["touching_covered"]),
            n(&history["touching_source"]),
            share(&history["percent"]),
            n(&history["examined"]),
            n(&history["limit"])
        )
    } else {
        "Recent changes: no commit history could be read.".to_owned()
    });
    let areas = report["uncovered_areas"].as_array();
    if let Some(areas) = areas.filter(|areas| !areas.is_empty()) {
        lines.push(format!(
            "\nUncovered areas, most changed first ({} of {}):",
            areas.len(),
            n(&report["areas_total"])
        ));
        lines.push(format!("  {unit:>7}  files    lines  directory"));
        lines.extend(areas.iter().map(|area| {
            format!(
                "  {:>7}  {:>5}  {:>7}  {}",
                n(&area["changes"]),
                n(&area["files"]),
                n(&area["lines"]),
                area["path"].as_str().unwrap_or(".")
            )
        }));
    }
    lines.push(format!(
        "\nNext: {}",
        report["next_step"].as_str().unwrap_or_default()
    ));
    lines.join("\n")
}
