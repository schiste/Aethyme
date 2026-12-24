//! Release channels and receipt validation.

use super::*;

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }
}

impl std::str::FromStr for UpdateChannel {
    type Err = UpdateError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "stable" => Ok(Self::Stable),
            "preview" => Ok(Self::Preview),
            _ => Err(UpdateError::InvalidChannel(value.to_string())),
        }
    }
}

impl InstallReceipt {
    pub fn validate(&self) -> Result<(), UpdateError> {
        if self.schema_version != INSTALL_RECEIPT_SCHEMA_VERSION {
            return Err(UpdateError::InvalidReceipt(format!(
                "unsupported schema {}",
                self.schema_version
            )));
        }
        if self.method != "aethyme-installer" {
            return Err(UpdateError::InvalidReceipt("unknown install method".into()));
        }
        for path in [
            &self.install_dir,
            &self.managed_root,
            &self.router_path,
            &self.engine_path,
            &self.current_link,
            &self.previous_link,
            &self.versions_dir,
        ] {
            if !path.is_absolute() {
                return Err(UpdateError::InvalidReceipt(format!(
                    "{} is not absolute",
                    path.display()
                )));
            }
        }
        if self.current_link != self.managed_root.join("current")
            || self.previous_link != self.managed_root.join("previous")
            || self.versions_dir != self.managed_root.join("versions")
            || self.managed_root != self.install_dir.join(".aethyme-managed")
            || self.router_path != self.install_dir.join("aethyme")
            || self.engine_path != self.install_dir.join("aethyme-engine-cli")
        {
            return Err(UpdateError::InvalidReceipt(
                "managed paths do not share the declared installation root".into(),
            ));
        }
        Ok(())
    }
}
