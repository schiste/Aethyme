//! Why a command could not run.

use super::*;

#[derive(Debug)]
pub(super) enum UsageError {
    Help,
    Message(String),
    Exit { message: String, code: u8 },
    SilentExit(u8),
}

impl<E: std::fmt::Display + 'static> From<E> for UsageError {
    fn from(err: E) -> Self {
        // `?` funnels every error through here, so this is the one place a
        // typed broker error can keep its class as an exit code.
        let typed = (&err as &dyn std::any::Any).downcast_ref::<crate::BrokerOpError>();
        if let Some(error) = typed {
            telemetry::set_outcome_reason(crate::exit_status::reason_for_broker_error(error));
        }
        let code = typed.map_or(
            crate::exit_status::FAILED,
            crate::exit_status::for_broker_error,
        );
        if code == crate::exit_status::FAILED {
            UsageError::Message(err.to_string())
        } else {
            UsageError::Exit {
                message: err.to_string(),
                code,
            }
        }
    }
}
