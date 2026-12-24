//! Loading the console configuration.

use super::*;

impl Default for ConsoleConfig {
    /// Singular by default. The failure it prevents -- two URLs serving
    /// different revisions -- is silent and costs real debugging time, while
    /// the cost of defaulting wrong for a large repository is one config line.
    fn default() -> Self {
        Self {
            mode: ConsoleMode::Singular,
            port_start: DEFAULT_CONSOLE_PORT,
            port_end: DEFAULT_CONSOLE_PORT_END,
            pool_limit: DEFAULT_CONSOLE_POOL_LIMIT,
            ttl_seconds: DEFAULT_CONSOLE_TTL_SECONDS,
        }
    }
}

impl ConsoleConfig {
    /// Unreadable, unparseable and unrecognised values all fall back to the
    /// default, matching `PromoteConfig::load`. A console mode is not worth
    /// failing a command over, and a repository that has never configured one
    /// is the common case rather than an error.
    pub fn load(main_root: &Path) -> Self {
        let mut config = Self::default();
        let Ok(Some((_, text))) =
            aethyme_config::read_config_toml(&main_root.join(aethyme_config::CONFIG_DIR), "config")
        else {
            return config;
        };
        let Ok(value) = text.parse::<toml::Value>() else {
            return config;
        };
        let Some(console) = value.get("console") else {
            return config;
        };
        if let Some(mode) = console
            .get("mode")
            .and_then(|v| v.as_str())
            .and_then(ConsoleMode::parse)
        {
            config.mode = mode;
        }
        if let Some(port) = console.get("port").and_then(port_value) {
            config.port_start = port;
        }
        if let Some(port) = console.get("port_end").and_then(port_value) {
            config.port_end = port;
        }
        if let Some(limit) = console
            .get("pool_limit")
            .and_then(|v| v.as_integer())
            .and_then(|v| u32::try_from(v).ok())
            .filter(|limit| *limit > 0)
        {
            config.pool_limit = limit;
        }
        if let Some(ttl) = console
            .get("ttl_seconds")
            .and_then(|v| v.as_integer())
            .and_then(|v| u64::try_from(v).ok())
            .filter(|ttl| *ttl > 0)
        {
            config.ttl_seconds = ttl;
        }
        // A range configured backwards would otherwise reach the allocator as
        // an empty range and refuse every console with a resource conflict,
        // which reads as contention rather than as the typo it is.
        if config.port_end < config.port_start {
            config.port_end = config.port_start;
        }
        config
    }

    /// The range actually reserved.
    ///
    /// `singular` pins the single configured port rather than allocating from
    /// the range. A stable URL is the whole point of that mode -- a console the
    /// operator cannot bookmark has not replaced the ambiguity it was meant to
    /// remove.
    pub fn effective_port_range(&self) -> (u16, u16) {
        match self.mode {
            ConsoleMode::Singular => (self.port_start, self.port_start),
            _ => (self.port_start, self.port_end),
        }
    }
}

fn port_value(value: &toml::Value) -> Option<u16> {
    value
        .as_integer()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|port| *port > 0)
}
