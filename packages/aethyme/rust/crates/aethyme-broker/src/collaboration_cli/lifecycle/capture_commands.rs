//! Capture release and notice.

use super::*;

/// Release only the contribution root of an exact committed capture receipt.
pub(in super::super) fn capture_release(root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    let flags = Flags::parse(rest, &["--operation", "--confirm"], &[])?;
    let operation_text = flags.one("--operation")?;
    let operation = capture::OperationId::parse(operation_text)
        .map_err(|error| Failure::usage(error.to_string()))?;
    let confirmation = parse_record(flags.one("--confirm")?)?;
    let mut store = open(root)?;
    let result = capture::release_retention(&mut store, &operation, &confirmation)
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let action = if result.released_now {
        "released_now"
    } else {
        "already_released_or_not_live"
    };
    Ok((
        json!({
            "schema":super::CAPTURE_RELEASE_SCHEMA,
            "operation_id":result.operation_id.as_str(),
            "receipt_record_id":result.receipt_record_id.as_str(),
            "released_now":result.released_now,
            "result":action,
            "root_kind":"contribution",
            "other_roots_may_retain_source":true,
            "source_erasure_claimed":false,
            "grants_dispatch":false
        }),
        format!(
            "capture {} contribution root: {}; other roots may retain source; this does not erase source\n",
            result.operation_id.as_str(),
            action
        ),
    ))
}

/// Append an idempotent notice for an already retained selected contribution.
/// The ingress path intentionally does not acquire the target owner lock.
pub(in super::super) fn capture_notice(
    root: &Path,
    verb: &str,
    rest: &[&str],
) -> Result<Output, Failure> {
    match verb {
        "ingest" => {
            let flags = Flags::parse(
                rest,
                &[
                    "--target",
                    "--issuer",
                    "--revision",
                    "--alias",
                    "--operation",
                ],
                &[],
            )?;
            let revision = parse_record(flags.one("--revision")?)?;
            let operation = OperationId::parse(flags.one("--operation")?)
                .map_err(|error| Failure::usage(error.to_string()))?;
            let mut store = open(root)?;
            let receipt = notices::ingest(
                &mut store,
                flags.one("--target")?,
                flags.one("--issuer")?,
                &revision,
                flags.one("--alias")?,
                &operation,
            )
            .map_err(|error| Failure::domain("capture_notice", error.to_string()))?;
            Ok((
                json!({
                    "schema":"aethyme.collab-capture-notice/experimental-v0",
                    "action":"ingest",
                    "notice":receipt.id.as_str(),
                    "status":receipt.status,
                    "received_ms":receipt.received_ms,
                    "idempotent_retry_safe":true,
                    "available_to_wave":false,
                    "dispatch_authority_granted":false
                }),
                format!(
                    "capture notice {}: {}; the owner tick must revalidate it before wave admission\n",
                    receipt.id.as_str(),
                    receipt.status
                ),
            ))
        }
        "list" => {
            let flags = Flags::parse(rest, &["--target", "--limit"], &[])?;
            let limit = flags
                .0
                .get("--limit")
                .and_then(|values| values.first())
                .map(|value| {
                    value
                        .parse::<usize>()
                        .map_err(|_| Failure::usage("--limit must be an integer from 1 to 512"))
                })
                .transpose()?
                .unwrap_or(100);
            let store = open(root)?;
            let rows = notices::list_for_target(&store, flags.one("--target")?, limit)
                .map_err(|error| Failure::domain("capture_notice", error.to_string()))?;
            let count = rows.len();
            Ok((
                json!({
                    "schema":"aethyme.collab-capture-notice/experimental-v0",
                    "action":"list",
                    "notices":rows,
                    "limit":limit,
                    "may_be_truncated":count == limit,
                    "dispatch_authority_granted":false
                }),
                format!(
                    "{count} capture notice row(s) listed; statuses are not dispatch authority\n"
                ),
            ))
        }
        _ => Err(Failure::usage("capture-notice requires ingest or list")),
    }
}
