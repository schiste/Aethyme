//! Summarizing, acknowledging, suppressing and projecting advisories.

use super::*;

impl Broker {
    pub fn advisory_delivery_summary(
        &self,
    ) -> Result<crate::AdvisoryDeliverySummary, BrokerOpError> {
        Ok(self.store.advisory_delivery_summary()?)
    }

    pub fn acknowledge_advisory(&mut self, id: i64) -> Result<Advisory, BrokerOpError> {
        let advisory = self.store.acknowledge_advisory(id)?;
        self.refresh_advisory_projection()?;
        Ok(advisory)
    }

    pub fn suppress_maintainer_advisory(&mut self, id: i64) -> Result<Advisory, BrokerOpError> {
        Ok(self.store.suppress_maintainer_advisory(id)?)
    }

    pub fn refresh_advisory_projection(&mut self) -> Result<PathBuf, BrokerOpError> {
        let main_root = self.main_root.clone();
        crate::advisories::project(&main_root, || {
            Ok(self
                .store
                .advisories(false)?
                .into_iter()
                .filter(|advisory| advisory.audience == crate::AdvisoryAudience::Session)
                .collect())
        })
    }
}
