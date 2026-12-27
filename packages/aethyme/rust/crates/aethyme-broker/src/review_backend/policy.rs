//! Loading and validating the routing policy.

use super::*;

impl ReviewRoutingPolicy {
    /// Load from `.aethyme/config.toml`, defaulting to disabled when the file or
    /// the table is absent.
    pub fn load(root: &Path) -> Result<Self, ReviewRoutingError> {
        // `.aethyme/config.toml`, `.yaml` or `.yml` (#1223), as TOML text.
        let Some((path, text)) =
            aethyme_config::read_config_toml(&root.join(aethyme_config::CONFIG_DIR), "config")?
        else {
            return Ok(Self::default());
        };
        let display = path.display().to_string();
        let value: toml::Value = text.parse().map_err(|source| ReviewRoutingError::Parse {
            path: display.clone(),
            source,
        })?;
        let Some(table) = value.get("review").and_then(|review| review.get("routing")) else {
            return Ok(Self::default());
        };
        let policy: Self =
            table
                .clone()
                .try_into()
                .map_err(|source| ReviewRoutingError::Parse {
                    path: display.clone(),
                    source,
                })?;
        policy.validate(&display)?;
        Ok(policy)
    }

    fn validate(&self, path: &str) -> Result<(), ReviewRoutingError> {
        if self.schema_version > REVIEW_ROUTING_SCHEMA_VERSION {
            return Err(ReviewRoutingError::UnsupportedSchema {
                path: path.to_string(),
                found: self.schema_version,
                supported: REVIEW_ROUTING_SCHEMA_VERSION,
            });
        }
        // A mention-less provider route would post a comment nobody is
        // listening for, and look from the outside exactly like a review that
        // was requested and never answered.
        let default_name = "default".to_string();
        let routes = std::iter::once((&default_name, &self.default_route)).chain(self.route.iter());
        for (review_type, route) in routes {
            if route.backend == ReviewBackend::ProviderComment && route.mention.is_none() {
                return Err(ReviewRoutingError::MentionRequired {
                    path: path.to_string(),
                    review_type: review_type.clone(),
                });
            }
            for (class, fallback) in &route.on_refusal {
                if fallback.backend == ReviewBackend::ProviderComment && fallback.mention.is_none()
                {
                    return Err(ReviewRoutingError::MentionRequired {
                        path: path.to_string(),
                        review_type: review_type.clone(),
                    });
                }
                // Escaping to the thing that just refused is not an escape.
                // It reads as a configured recovery and behaves as a second
                // refusal, which is worse than declaring nothing: the operator
                // believes the dimension has an exit.
                //
                // The mention is part of the identity, so provider A falling
                // back to provider B is a real edge and is allowed.
                if fallback.backend == route.backend && fallback.mention == route.mention {
                    return Err(ReviewRoutingError::FallbackIsNoOp {
                        path: path.to_string(),
                        review_type: review_type.clone(),
                        class: class.label().to_string(),
                    });
                }
            }
        }
        Ok(())
    }
}
