# Offline host usage reconciliation

Reconcile a development pilot's independently recorded host turn inventory
with a reviewed, allowlisted host/provider usage export. The reconciler does
not call providers, read raw session logs, or contact the network. The host
must independently enumerate every provider request, including retries and
failed attempts. Allocate opaque unique turn IDs before each request and
preserve the inventory even if a response or usage record is missing. Bind
the final inventory digest in a separately trusted handoff before reconciling
against usage observations. Building both files from the same response log
cannot expose missing turns.

```sh
python -m aethyme_eval.retrieval.pilot_usage inventory.json observations.json \
  --inventory-sha256 <independently-recorded-sha256>
```

The inventory is a JSON object with schema
`aethyme-pilot-usage-inventory/v1` and an `invocations` list (1–30). Each
invocation contains exactly `pins` (the pilot agent pins from [pilot.md](pilot.md)),
`nanousd_per_token` (the frozen task tariff using the three existing disjoint
token price keys), and a nonempty `turns` list. Each expected turn has exactly
`turn_id`, `provider`, and `model`. Turn IDs are globally unique, including
across invocations; invocation, cache namespace and task/arm identities are
also unique. The provider model identifier may differ from the pilot model
configuration. Export only approved opaque identity strings using ASCII
letters, digits, dot, underscore, colon, slash and hyphen, up to 256
characters. All invocations use the same frozen tariff.

The observations file is a JSON object with schema
`aethyme-pilot-usage-observations/v1` and a `turns` list. Every observed turn
contains its exact expected three turn fields, the exact invocation `pins`,
and these five fields:

| Field | Meaning |
| --- | --- |
| `input_tokens` | Inclusive total input tokens used by the provider |
| `cached_input_tokens` | Cache-hit tokens included in input tokens |
| `output_tokens` | Total output tokens used by the provider |
| `actual_provider_nanousd` | Independently observed provider charge, or null |
| `actual_tool_nanousd` | Independently observed tool charge, or null |

Token counts and known charges are nonnegative integers. Charges are
expressed in billionths of one US dollar. Use null for an unavailable charge,
including unavailable charge data from a failed turn. A turn with missing
token counts has no valid usage record and leaves its invocation incomplete.
The adapter must normalize differing provider counter conventions before
export, with independent review. Never double-count cached input or reasoning
tokens already included in the exported totals. Include zero charges only
when independently established. The expected IDs and records must come from
the host's trusted metering boundary. Use only synthetic or otherwise
approved sanitized exports. Do not copy prompts, completions, messages,
credentials or private logs into either file.

Reports contain per-invocation usage vectors, total tokens and their cost
under frozen prices. These fields are null for an invocation affected by
missing, repeated, misattributed or unexpected turns. Any unlisted record
makes the aggregate incomplete. Known totals cover fully reconciled
invocations only, with explicit counts of incomplete invocations. Known
actual charges from those invocations are reported separately. Total actual
charges remain null unless every turn in scope has a known charge of that
type. A valid zero is distinct from an unknown. The modeled tariff is an
estimate and provides no evidence of an actual bill.

The CLI exits 0 for complete in-budget token reconciliation (even if actual
charges are unknown), 1 for incomplete reconciliation or a measured budget
overrun, and 2 for invalid inputs or an inventory digest mismatch. A
nonzero exit must prevent accepting the export as complete accounting.
The result remains distinct from verdicts and qualification. Offline
reconciliation cannot demonstrate the host produced authentic or exhaustive
inventories, provider-side cache isolation, or permission to perform paid
calls. Trust and independently review the capture/export process.
