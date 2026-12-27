//! Reading receipts.

use super::*;

pub(super) fn read_receipt_bytes(path: &Path, uid: u32) -> io::Result<Option<Vec<u8>>> {
    use std::os::unix::fs::MetadataExt as _;
    let Some((bytes, metadata)) = crate::pr_watch_service_install::existing(path, uid)? else {
        return Ok(None);
    };
    if metadata.nlink() != 1 || bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service receipt is linked or exceeds its read budget",
        ));
    }
    Ok(Some(bytes))
}

pub(super) fn read_control(plan: &Plan) -> io::Result<Option<ControlReceipt>> {
    let path = plan.directory.join("control.json");
    let uid = plan.uid;
    let Some(bytes) = read_receipt_bytes(&path, uid)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service control receipt exceeds its read budget",
        ));
    }
    let receipt: ControlReceipt = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if receipt.schema != CONTROL_SCHEMA
        || receipt.plan_digest != plan.digest
        || receipt.generation != plan.generation
    {
        return Err(invalid(
            "GC service control receipt belongs to another generation",
        ));
    }
    Ok(Some(receipt))
}

pub(super) fn write_control(plan: &Plan, receipt: &ControlReceipt) -> io::Result<()> {
    let bytes = serde_json::to_vec(receipt).map_err(io::Error::other)?;
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service control receipt exceeds its write budget",
        ));
    }
    let target = plan.directory.join("control.json");
    let _previous_control = read_control(plan)?;
    crate::atomic_file::with_synced_temporary(&target, &bytes, |temporary| {
        fs::rename(temporary, &target)
    })?;
    fs::File::open(&plan.directory)?.sync_all()
}

pub(super) fn read_last_pass(plan: &Plan) -> io::Result<Option<LastPassReceipt>> {
    let uid = plan.uid;
    let Some(bytes) = read_receipt_bytes(&plan.receipt_path, uid)? else {
        return Ok(None);
    };
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service last-pass receipt exceeds its read budget",
        ));
    }
    let receipt: LastPassReceipt = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if receipt.schema != RECEIPT_SCHEMA || receipt.repository_uuid != plan.repository_uuid {
        return Err(invalid(
            "GC service last-pass receipt belongs to another service",
        ));
    }
    // Another generation's pass is no pass of this one: reading it as an
    // error would fail `status` and every later receipt write until a hand
    // refresh. The next pass overwrites it.
    if receipt.generation != plan.generation {
        crate::phase_telemetry::add("gc_service_foreign_generation_receipt", Duration::ZERO);
        return Ok(None);
    }
    Ok(Some(receipt))
}
