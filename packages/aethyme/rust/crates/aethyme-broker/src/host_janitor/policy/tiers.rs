//! Looking a tier up.

use super::*;

impl Tier {
    pub fn number(self) -> u8 {
        match self {
            Self::Routine => 0,
            Self::Low => 1,
            Self::Critical => 2,
        }
    }
}

impl Policy {
    /// The tier a free-space reading selects. Unknown free space is no
    /// pressure: the routine still runs, nothing escalates.
    pub fn tier(&self, free_bytes: Option<u64>) -> Tier {
        match free_bytes {
            Some(free) if free < self.tier2_below_bytes => Tier::Critical,
            Some(free) if free < self.tier1_below_bytes => Tier::Low,
            _ => Tier::Routine,
        }
    }

    pub fn ages(&self, tier: Tier) -> Ages {
        self.tiers[usize::from(tier.number())]
    }
}
