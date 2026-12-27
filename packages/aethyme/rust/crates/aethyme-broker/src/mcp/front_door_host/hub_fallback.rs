use super::*;

/// The fallback reasons that mean "this server cannot be shared with this
/// client" and so get a private process. Every other reason (a server that
/// does not initialize, a busy or unhealthy one) is one a second process
/// would repeat, so it stays a 503.
pub(super) fn private_fallback(reason: &str) -> bool {
    matches!(reason, "protocol_version" | "upstream_restarting")
}

/// A hub fallback becomes a private server for this one session, as it does
/// for `aethyme mcp hub` clients; any other failure stays a failure.
pub(in super::super) fn or_private(
    outcome: Result<Connected, HubFailure>,
    private: &dyn StdioConnector,
    initialize: &[u8],
) -> Result<Connected, String> {
    match outcome {
        Ok(connected) => Ok(connected),
        Err(HubFailure::Refused(reason)) => Err(reason),
        Err(HubFailure::Fallback(reason)) if !private_fallback(&reason) => Err(reason),
        Err(HubFailure::Fallback(reason)) => {
            let _span = crate::phase_telemetry::span("mcp_front_door_hub_fallback");
            eprintln!(
                "aethyme mcp front-door: the hub fell back ({}); serving this session privately",
                reason
                    .chars()
                    .filter(char::is_ascii_graphic)
                    .take(40)
                    .collect::<String>()
            );
            private.connect(initialize)
        }
    }
}

impl HubConnector {
    pub(super) fn through_hub(&self, initialize: &[u8]) -> Result<Connected, HubFailure> {
        let (stream, mut reader) =
            hub_client::open_attach(&self.plan, ATTACH_BUDGET, None, Some(&self.route))
                .map_err(HubFailure::Refused)?;
        let mut line = initialize.to_vec();
        line.push(b'\n');
        stream
            .set_read_timeout(Some(hub_client::INITIALIZE_BUDGET))
            .and_then(|()| {
                let mut writer = &stream;
                writer.write_all(&line)
            })
            .map_err(|error| HubFailure::Refused(format!("hub_write:{:?}", error.kind())))?;
        let reply = match read_message(&mut reader) {
            Ok(Some(reply)) => reply,
            _ => return Err(HubFailure::Refused("no_initialize_answer".into())),
        };
        if let Ok(control) = serde_json::from_slice::<Value>(&reply)
            && let Some(kind) = control.get("aethyme_hub").and_then(Value::as_str)
        {
            let reason = control
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or(kind)
                .to_string();
            return Err(if kind == "fallback" {
                HubFailure::Fallback(reason)
            } else {
                HubFailure::Refused(reason)
            });
        }
        stream
            .set_read_timeout(None)
            .map_err(|_| HubFailure::Refused("hub_socket_unusable".into()))?;
        Ok((StdioChannel::over_socket(stream, Box::new(reader)), reply))
    }
}

impl StdioConnector for HubConnector {
    fn connect(&self, initialize: &[u8]) -> Result<Connected, String> {
        or_private(self.through_hub(initialize), &self.private, initialize)
    }
}
