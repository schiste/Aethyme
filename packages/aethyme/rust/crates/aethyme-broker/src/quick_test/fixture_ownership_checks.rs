//! Refusing to open a broker whose database is outside the owned fixture.

use super::{QuickTestError, TempRepo};
use crate::{Broker, BrokerOpError};

impl TempRepo {
    pub(super) fn ensure_broker_database_is_owned(&self) -> Result<(), QuickTestError> {
        let expected = self.path.join(crate::BROKER_DB_RELPATH);
        let resolved = crate::broker_db_path(&self.path)
            .map_err(|error| QuickTestError::Broker(BrokerOpError::from(error)))?;
        if resolved != expected {
            return Err(QuickTestError::BrokerDatabaseRedirected { expected, resolved });
        }
        Ok(())
    }

    pub(super) fn open_broker(&self) -> Result<Broker, QuickTestError> {
        self.ensure_broker_database_is_owned()?;
        self.storage()
            .open(&self.path)
            .map_err(QuickTestError::Broker)
    }
}
