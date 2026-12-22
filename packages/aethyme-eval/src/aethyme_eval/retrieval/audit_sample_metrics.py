"""Check the shortcut against a full suite and estimate judge error on random audits."""


def results_by_group(rows, groups):
    results = {}
    for row in rows:
        group = row["id"]
        if (
            group not in groups
            or group in results
            or any(
                type(row[field]) is not bool and row[field] is not None
                for field in ("regression", "shortcut_regression", "judge_success", "human_success")
            )
            or type(row["critical"]) is not bool
        ):
            raise ValueError("invalid or duplicate result")
        results[group] = row
    if set(results) != set(groups):
        raise ValueError("full-suite results must cover the frozen inventory")
    return results


def calibration(ids, results):
    report = {}
    for predicted in (True, False):
        name = "predicted_success" if predicted else "predicted_failure"
        sampled = [results[group] for group in ids if results[group]["judge_success"] is predicted]
        known = [row for row in sampled if row["human_success"] is not None]
        errors = sum(row["human_success"] != predicted for row in known)
        report[name] = {
            "sampled": len(sampled),
            "known": len(known),
            "unknown": len(sampled) - len(known),
            "errors": errors,
            "error_rate": errors / len(known) if known else None,
        }
    return report


def summarize(groups, results, selected, audit):
    report = {}
    slices = {"all": set(groups)}
    for group, row in groups.items():
        for name in {f"workflow:{row['workflow']}", *(f"slice:{s}" for s in row["slices"])}:
            slices.setdefault(name, set()).add(group)
    for name, members in sorted(slices.items()):
        regressions = {group for group in members if results[group]["regression"] is True}
        unknown = {group for group in members if results[group]["regression"] is None}
        detected = {
            group
            for group in regressions & selected
            if results[group]["shortcut_regression"] is True
        }
        missed = regressions - detected
        targeted = {group for group in members if groups[group]["targeted_dispute"]}
        full_known = members - unknown
        report[name] = {
            "groups": len(members),
            "full_suite_unknown": len(unknown),
            "full_suite_regressions": len(regressions),
            "shortcut_groups": len(members & selected),
            "shortcut_misses": len(missed),
            "shortcut_miss_rate": len(missed) / len(regressions) if regressions else None,
            "critical_misses": sum(results[group]["critical"] for group in missed),
            "shortcut_unknown": sum(
                results[group]["shortcut_regression"] is None for group in members & selected
            ),
            "shortcut_false_alarms": sum(
                results[group]["shortcut_regression"] is True
                and results[group]["regression"] is False
                for group in full_known & selected
            ),
            "random_audit": calibration(members & audit, results),
            "targeted_disputes": calibration(targeted, results),
            "judge_unknown": sum(results[group]["judge_success"] is None for group in members),
        }
    return report
