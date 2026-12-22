//! Measurement contract shared by history, SQL readers and renderers.
use crate::insights::Window;
use serde::Serialize;
use std::collections::BTreeMap;

pub(crate) mod history;
#[cfg(test)]
mod tests;

pub(crate) const ROW_LIMIT: usize = 50_000;

pub(crate) fn enabled() -> bool {
    std::env::var_os("AETHYME_KNOWLEDGE_M0").as_deref() == Some(std::ffi::OsStr::new("1"))
}

#[derive(Default, Debug, Serialize)]
pub(crate) struct Series {
    pub scanned: usize,
    pub included: usize,
    pub excluded: usize,
    pub invalid: usize,
    pub unattributed: usize,
    pub truncated: bool,
    pub first_ms: Option<i64>,
    pub last_ms: Option<i64>,
    pub bytes: Option<u64>,
    pub read_us: u128,
    pub unavailable: Option<&'static str>,
}

impl Series {
    pub fn include(&mut self, ts: i64) {
        self.included += 1;
        self.first_ms = Some(self.first_ms.map_or(ts, |old| old.min(ts)));
        self.last_ms = Some(self.last_ms.map_or(ts, |old| old.max(ts)));
    }

    pub fn state(&self) -> &'static str {
        if let Some(reason) = self.unavailable {
            return reason;
        }
        if self.truncated {
            return "truncated";
        }
        if self.invalid > 0 {
            return if self.included == 0 {
                "invalid"
            } else {
                "partial"
            };
        }
        if self.scanned == 0 {
            return "empty";
        }
        if self.included == 0 {
            return "outside_window";
        }
        "observed"
    }
}

#[derive(Debug)]
pub(crate) struct Report {
    pub window: Window,
    pub series: BTreeMap<&'static str, Series>,
}

impl Report {
    pub fn json(&self) -> serde_json::Value {
        let series: BTreeMap<_, _> = self
            .series
            .iter()
            .map(|(name, s)| {
                let mut item = serde_json::json!(s);
                item["state"] = s.state().into();
                item["valid_fraction"] = serde_json::json!(
                    (s.scanned > 0).then(|| (s.scanned - s.invalid) as f64 / s.scanned as f64)
                );
                (*name, item)
            })
            .collect();
        serde_json::json!({
            "schema":"aethyme.broker.measurement/v1",
            "cohort":"repository_retained", "window":self.window,
            "bounds":"[from_ms,until_ms)", "clock":"unix_utc_ms",
            "snapshot_series":["optimization.starvation"],
            "release_source":"commands", "series":series,
        })
    }
}
