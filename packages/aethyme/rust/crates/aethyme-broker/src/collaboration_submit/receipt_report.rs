//! A capture receipt as submit reports it.

use super::*;

impl From<&CaptureReceipt> for ReceiptReport {
    fn from(receipt: &CaptureReceipt) -> Self {
        Self {
            status: receipt.status,
            durability: receipt.durability.clone(),
            contribution: receipt.contribution.as_str().to_string(),
            base_snapshot: receipt.base.as_str().to_string(),
            result_snapshot: receipt.result.as_str().to_string(),
            retention: receipt.retention.describe(),
            receipt_record: receipt.receipt_record_id.as_str().to_string(),
        }
    }
}
