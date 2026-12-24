//! A contribution or scenario of a case, by id.

use super::{CaseInput, ContributionInput, ScenarioInput};

impl CaseInput {
    pub fn contribution(&self, id: &str) -> &ContributionInput {
        self.contributions
            .iter()
            .find(|contribution| contribution.id == id)
            .unwrap_or_else(|| panic!("{}: no contribution {id}", self.case))
    }

    pub fn scenario(&self, id: &str) -> &ScenarioInput {
        self.scenarios
            .iter()
            .find(|scenario| scenario.id == id)
            .unwrap_or_else(|| panic!("{}: no scenario {id}", self.case))
    }
}
