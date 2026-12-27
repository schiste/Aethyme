//! Loading the windows and judging a session.

use super::*;

impl StaleSessionPolicy {
    pub(crate) fn window_ms(&self, class: StaleWorkClass) -> i64 {
        match class {
            StaleWorkClass::Landed => self.landed_ms,
            StaleWorkClass::PushedUnmerged => self.pushed_ms,
            StaleWorkClass::Unpushed => self.unpushed_ms,
        }
    }

    /// Read the policy from `[cleanup]` of the primary checkout's config. A
    /// missing file, table or key is the default; an invalid value is an
    /// error, which keeps the session open.
    pub(crate) fn load(main_root: &Path) -> Result<Self, String> {
        let Some((path, text)) = crate::cleanup_config::cleanup_config_toml(main_root)
            .map_err(|error| error.to_string())?
        else {
            return Ok(Self::default());
        };
        let root: toml::Value = toml::from_str(&text)
            .map_err(|error| format!("cannot parse {}: {error}", path.display()))?;
        Self::from_cleanup_table(root.get("cleanup"))
    }

    /// The policy one parsed `[cleanup]` value describes.
    pub(crate) fn from_cleanup_table(table: Option<&toml::Value>) -> Result<Self, String> {
        let mut policy = Self::default();
        let Some(table) = table else {
            return Ok(policy);
        };
        let table = table
            .as_table()
            .ok_or_else(|| "[cleanup] must be a table".to_string())?;
        for (key, value) in table {
            if !is_policy_key(key) {
                continue;
            }
            validate_key(key, value)?;
            if key == AUTO_CLOSE_KEY {
                policy.auto_close = value.as_bool().unwrap_or(true);
                continue;
            }
            if key == RESCUE_KEY {
                policy.rescue_ms = parse_rescue_days(value)?.saturating_mul(24 * HOUR_MS);
                continue;
            }
            let ms = parse_hours(key, value)?.saturating_mul(HOUR_MS);
            match key.as_str() {
                LANDED_KEY => policy.landed_ms = ms,
                PUSHED_KEY => policy.pushed_ms = ms,
                UNPUSHED_KEY => policy.unpushed_ms = ms,
                _ => policy.notice_ms = ms,
            }
        }
        Ok(policy)
    }

    /// Judge a session of `class` whose newest activity is `activity_ms`.
    /// `noted_at_ms` is when the latest closing-soon note was left; a note
    /// older than the activity no longer counts. A session holding work
    /// closes only once such a note has stood for the notice period, so a
    /// worker that did not run, a sleeping host or a clock jump never skips
    /// the notice.
    pub(crate) fn judge(
        &self,
        class: StaleWorkClass,
        activity_ms: i64,
        now_ms: i64,
        noted_at_ms: Option<i64>,
    ) -> StaleClassVerdict {
        let window_due = activity_ms.saturating_add(self.window_ms(class));
        if !class.holds_work() || self.notice_ms <= 0 {
            return if now_ms >= window_due {
                StaleClassVerdict::Due {
                    due_at_ms: window_due,
                }
            } else {
                StaleClassVerdict::NotDue {
                    due_at_ms: window_due,
                    revisit_at_ms: window_due,
                }
            };
        }
        let notice_at = window_due.saturating_sub(self.notice_ms);
        if now_ms < notice_at {
            return StaleClassVerdict::NotDue {
                due_at_ms: window_due,
                revisit_at_ms: notice_at,
            };
        }
        match noted_at_ms.filter(|noted| *noted >= activity_ms) {
            None => StaleClassVerdict::NeedsNotice {
                due_at_ms: window_due.max(now_ms.saturating_add(self.notice_ms)),
            },
            Some(noted) => {
                let close_at = window_due.max(noted.saturating_add(self.notice_ms));
                if now_ms >= close_at {
                    StaleClassVerdict::Due {
                        due_at_ms: close_at,
                    }
                } else {
                    StaleClassVerdict::NotDue {
                        due_at_ms: close_at,
                        revisit_at_ms: close_at,
                    }
                }
            }
        }
    }
}
