//! Reading advisories and their delivery.

use super::*;

impl Broker {
    pub fn advisory_list(&self, include_acknowledged: bool) -> Result<AdvisoryList, BrokerOpError> {
        let advisories = self.store.advisories(include_acknowledged)?;
        let outstanding_count = advisories
            .iter()
            .filter(|advisory| {
                advisory.resolution_state == crate::AdvisoryResolutionState::Outstanding
            })
            .count();
        Ok(AdvisoryList {
            advisories,
            outstanding_count,
            includes_acknowledged: include_acknowledged,
        })
    }

    pub fn advisory(&self, id: i64) -> Result<Advisory, BrokerOpError> {
        self.store
            .advisory(id)?
            .ok_or_else(|| BrokerError::AdvisoryNotFound(id).into())
    }

    pub fn record_advisories_shown(
        &mut self,
        advisories: &[Advisory],
        surface: crate::AdvisoryDeliverySurface,
    ) -> Result<(), BrokerOpError> {
        Ok(self.store.record_advisories_shown(advisories, surface)?)
    }

    pub fn advisory_delivery_metrics(
        &self,
    ) -> Result<Vec<crate::AdvisoryDeliveryMetric>, BrokerOpError> {
        Ok(self.store.advisory_delivery_metrics()?)
    }
}
