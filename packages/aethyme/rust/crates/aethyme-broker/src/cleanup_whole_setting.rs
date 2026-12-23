//! `[cleanup]` settings that are one whole number with an off switch: `true`
//! or absent is the default, `false` and `0` are off.

use std::path::Path;

/// One such setting.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WholeSetting {
    pub(crate) key: &'static str,
    pub(crate) default: u32,
    pub(crate) max: u32,
}

/// Days a closed adopted checkout stays unused before the retirement lane
/// retires it.
pub(crate) const RETIRE_ADOPTED_AFTER_DAYS: WholeSetting = WholeSetting {
    key: "retire_adopted_checkouts_after_days",
    default: 3,
    max: 3_650,
};

/// Dead worktree registrations one background pass removes at most.
pub(crate) const PRUNE_DEAD_REGISTRATIONS: WholeSetting = WholeSetting {
    key: "prune_dead_worktree_registrations",
    default: 200,
    max: 10_000,
};

impl WholeSetting {
    /// The setting from its `[cleanup]` value.
    pub(crate) fn parse(&self, value: Option<&toml::Value>) -> Result<u32, String> {
        match value {
            None | Some(toml::Value::Boolean(true)) => Ok(self.default),
            Some(toml::Value::Boolean(false)) => Ok(0),
            Some(toml::Value::Integer(number)) if (0..=i64::from(self.max)).contains(number) => {
                Ok(u32::try_from(*number).unwrap_or(0))
            }
            Some(_) => Err(format!(
                "[cleanup] {} must be true, false or a whole number from 0 to {}",
                self.key, self.max
            )),
        }
    }

    /// The configured setting; off when the configuration cannot be read or
    /// is invalid, as the removal lanes treat an unreadable policy.
    pub(crate) fn configured(&self, main_root: &Path) -> u32 {
        let text = match crate::cleanup_config::cleanup_config_toml(main_root) {
            Ok(None) => return self.default,
            Ok(Some((_, text))) => text,
            Err(_) => return 0,
        };
        let Ok(root) = toml::from_str::<toml::Value>(&text) else {
            return 0;
        };
        self.parse(root.get("cleanup").and_then(|table| table.get(self.key)))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_and_false_are_off_and_anything_else_is_refused() {
        let setting = RETIRE_ADOPTED_AFTER_DAYS;
        assert_eq!(setting.parse(None), Ok(3));
        assert_eq!(setting.parse(Some(&toml::Value::Boolean(true))), Ok(3));
        assert_eq!(setting.parse(Some(&toml::Value::Boolean(false))), Ok(0));
        assert_eq!(setting.parse(Some(&toml::Value::Integer(0))), Ok(0));
        assert_eq!(setting.parse(Some(&toml::Value::Integer(14))), Ok(14));
        for bad in [
            toml::Value::Integer(-1),
            toml::Value::Integer(3_651),
            toml::Value::String("3".into()),
        ] {
            assert!(setting.parse(Some(&bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_unreadable_or_invalid_configuration_turns_the_lane_off() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(RETIRE_ADOPTED_AFTER_DAYS.configured(root.path()), 3);
        std::fs::create_dir_all(root.path().join(".aethyme")).unwrap();
        let config = root.path().join(".aethyme/config.toml");
        std::fs::write(
            &config,
            "[cleanup]\nretire_adopted_checkouts_after_days = 9\n",
        )
        .unwrap();
        assert_eq!(RETIRE_ADOPTED_AFTER_DAYS.configured(root.path()), 9);
        std::fs::write(
            &config,
            "[cleanup]\nretire_adopted_checkouts_after_days = -4\n",
        )
        .unwrap();
        assert_eq!(RETIRE_ADOPTED_AFTER_DAYS.configured(root.path()), 0);
    }
}
