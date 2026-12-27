use super::*;

impl RepairMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RepairMode::Auto => "auto",
            RepairMode::Report => "report",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "auto" => Some(RepairMode::Auto),
            "report" => Some(RepairMode::Report),
            _ => None,
        }
    }
}

impl ArgsMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ArgsMode::Caller => "caller",
            ArgsMode::Pinned => "pinned",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "caller" => Some(ArgsMode::Caller),
            "pinned" => Some(ArgsMode::Pinned),
            _ => None,
        }
    }
}
