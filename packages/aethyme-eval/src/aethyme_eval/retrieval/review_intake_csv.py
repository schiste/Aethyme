"""Parse private, completed review worksheets without guessing missing judgments."""

import csv
import io
import json
from unicodedata import normalize as unicode_normalize

from .review_gate_labels import normalize

COLUMNS = (
    "id",
    "question",
    "proposed_revision",
    "applicable",
    "independence_group",
    "answerability",
    "grades",
    "sufficient_sets",
    "forbidden",
    "stale",
    "expected_outcome",
    "notes",
)
JUDGMENT_FIELDS = (
    "answerability",
    "grades",
    "sufficient_sets",
    "forbidden",
    "stale",
    "expected_outcome",
)
PLACEHOLDERS = {
    "",
    "-",
    "?",
    "n/a",
    "na",
    "none",
    "null",
    "pending",
    "tbd",
    "todo",
    "unknown",
    "placeholder",
}


def required_text(value):
    if not isinstance(value, str):
        raise ValueError("required value must be text")
    key = " ".join(unicode_normalize("NFKC", value).casefold().split())
    if key in PLACEHOLDERS or key.startswith(("todo:", "tbd:", "placeholder:")):
        raise ValueError("missing or placeholder value")
    return key


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON object key")
        result[key] = value
    return result


def judgment(row, revision):
    if row["applicable"].strip().casefold() in {"no", "false"}:
        required_text(row["notes"])
        if any(row[field].strip() for field in JUDGMENT_FIELDS):
            raise ValueError("excluded case has unexpected judgment fields")
        return None
    result = {
        "revision": revision,
        "answerability": row["answerability"],
        "expected_outcome": row["expected_outcome"].strip(),
        **{
            field: json.loads(row[field], object_pairs_hook=unique_object)
            for field in ("grades", "sufficient_sets", "forbidden", "stale")
        },
    }
    required_text(result["expected_outcome"])
    normalized = normalize(result, revision)
    for span in result["grades"]:
        required_text(span)
    for spans in [result["forbidden"], result["stale"], *result["sufficient_sets"]]:
        for span in spans:
            required_text(span)
        if len(set(spans)) != len(spans):
            raise ValueError("duplicate evidence span")
    if len(normalized["sufficient_sets"]) != len(result["sufficient_sets"]):
        raise ValueError("duplicate sufficient set")
    return result


def read_worksheet(raw, cases, prompts, revision):
    reader = csv.DictReader(io.StringIO(raw.decode("utf-8-sig"), newline=""), strict=True)
    if reader.fieldnames != list(COLUMNS):
        raise ValueError("unexpected worksheet header")
    rows = {}
    for row in reader:
        if None in row or any(value is None for value in row.values()):
            raise ValueError("malformed worksheet row")
        case_id = row["id"]
        if case_id not in cases or case_id in rows:
            raise ValueError("unknown or duplicate worksheet id")
        case = cases[case_id]
        applicability = row["applicable"].strip().casefold()
        expected = {"yes", "true"} if case["eligible"] else {"no", "false"}
        if (
            row["question"] != prompts[case_id]
            or row["proposed_revision"] != revision
            or row["independence_group"] != case["group"]
            or applicability not in expected
        ):
            raise ValueError("worksheet does not match frozen case metadata")
        rows[case_id] = judgment(row, revision)
    return rows
