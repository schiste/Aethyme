use super::*;

impl Recorder {
    /// Milliseconds and occurrence counts per span, by name.
    pub(crate) fn totals(&self) -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
        let Ok(accumulated) = self.0.lock() else {
            return Default::default();
        };
        let totals = &accumulated.totals;
        let millis = totals
            .iter()
            .map(|(name, total)| (name.to_string(), total.micros / 1000))
            .collect();
        let counts = totals
            .iter()
            .map(|(name, total)| (name.to_string(), total.count))
            .collect();
        (millis, counts)
    }

    /// Microseconds per span, by name; for harnesses that need finer than
    /// [`Recorder::totals`]'s milliseconds.

    #[cfg(test)]
    pub(crate) fn totals_micros(&self) -> BTreeMap<String, u64> {
        let Ok(accumulated) = self.0.lock() else {
            return Default::default();
        };
        accumulated
            .totals
            .iter()
            .map(|(name, total)| (name.to_string(), total.micros))
            .collect()
    }

    /// The structured fields attached with [`attach`], by name.
    pub(crate) fn attachments(&self) -> BTreeMap<String, serde_json::Value> {
        let Ok(accumulated) = self.0.lock() else {
            return BTreeMap::new();
        };
        let mut attachments: BTreeMap<String, serde_json::Value> = accumulated
            .attachments
            .iter()
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect();
        if !accumulated.distinct.is_empty() {
            let counts: BTreeMap<&str, usize> = accumulated
                .distinct
                .iter()
                .map(|(name, ids)| (*name, ids.len()))
                .collect();
            attachments.insert("phase_distinct_counts".into(), serde_json::json!(counts));
        }
        attachments
    }
}
