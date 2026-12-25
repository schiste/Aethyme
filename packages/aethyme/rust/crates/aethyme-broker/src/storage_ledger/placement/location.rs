//! Where recovery data may be placed, as configured.

use super::*;

/// Where one kind of data goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// Host state (archives) or the host cache (gate caches).
    #[default]
    Host,
    /// An adopted storage root.
    Storage,
}

impl Location {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Storage => "storage",
        }
    }
}

/// `storage.toml` `[placement]`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Placement {
    pub recovery_archives: Location,
    pub gate_caches: Location,
    /// The storage root to use; when absent, the one adopted root (several
    /// make the choice ambiguous, and placement stays on the host).
    pub storage_root: Option<PathBuf>,
}

/// The file as placement reads it: `[budget]` is read by
/// [`super::Budgets::load`].
#[derive(Debug, Default, Deserialize)]
struct PlacementFile {
    #[serde(default)]
    pub(super) placement: Placement,
}

impl Placement {
    /// `<host state>/storage.toml` `[placement]`; an unreadable or invalid
    /// table keeps everything on the host and says why.
    pub fn load(host_state: &Path) -> (Self, Option<String>) {
        match fs::read_to_string(host_state.join(BUDGET_FILE)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(error) => (Self::default(), Some(format!("{BUDGET_FILE}: {error}"))),
            Ok(text) => match toml::from_str::<PlacementFile>(&text) {
                Ok(file) => (file.placement, None),
                Err(error) => (Self::default(), Some(format!("{BUDGET_FILE}: {error}"))),
            },
        }
    }

    pub(super) fn configured(&self, data: Data) -> Location {
        match data {
            Data::RecoveryArchives => self.recovery_archives,
            Data::GateCaches => self.gate_caches,
        }
    }
}
