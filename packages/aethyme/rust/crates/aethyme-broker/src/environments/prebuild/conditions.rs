//! Conditions a prebuild waits for.

use super::{Condition, GateInputs, PrebuildState, Status};

fn minutes(text: &str) -> Option<u16> {
    let (hours, mins) = text.split_once(':')?;
    if hours.len() != 2 || mins.len() != 2 {
        return None;
    }
    let (hours, mins) = (hours.parse::<u16>().ok()?, mins.parse::<u16>().ok()?);
    (hours < 24 && mins < 60).then_some(hours * 60 + mins)
}

impl Condition {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text == "host_idle" {
            return Ok(Self::HostIdle);
        }
        let window = |rest: &str| {
            let (start, end) = rest.split_once('-')?;
            let (start, end) = (minutes(start)?, minutes(end)?);
            (start != end).then_some((start, end))
        };
        let parsed = match text.split_once(':') {
            Some(("inside", rest)) => window(rest).map(|(s, e)| Self::Inside(s, e)),
            Some(("outside", rest)) => window(rest).map(|(s, e)| Self::Outside(s, e)),
            _ => None,
        };
        parsed.ok_or_else(|| {
            format!(
                "when condition {text:?} is invalid; expected host_idle, inside:HH:MM-HH:MM or outside:HH:MM-HH:MM with two different times"
            )
        })
    }

    pub(super) fn holds(self, inputs: &GateInputs, quiet_minutes: u64) -> bool {
        let inside = |start: u16, end: u16| {
            let now = inputs.local_minutes;
            if start < end {
                (start..end).contains(&now)
            } else {
                now >= start || now < end
            }
        };
        match self {
            Self::HostIdle => inputs.last_activity_ms.is_none_or(|last| {
                inputs.now_ms.saturating_sub(last) >= quiet_minutes as i64 * 60_000
            }),
            Self::Inside(start, end) => inside(start, end),
            Self::Outside(start, end) => !inside(start, end),
        }
    }
}

impl PrebuildState {
    /// Whether the supervisor must stay up for this prebuild.
    pub fn pending(&self) -> bool {
        matches!(self.status, Status::Waiting | Status::New)
    }
}
