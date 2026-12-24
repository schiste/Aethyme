//! What a preview leaves for its confirmation. New records get random IDs, so
//! the previewed selection is kept; the digest binds it to the selection file,
//! the commit, the catalogue revision and the candidate.
use super::*;

pub(super) struct Pending {
    input: Vec<u8>,
    pub selection: Value,
    pub head: String,
}

impl Pending {
    pub(super) fn read(root: &Path) -> Result<Self, Refusal> {
        let file = root.join(".aethyme/knowledge/selection.json");
        let unreadable = (
            "invalid",
            "Write .aethyme/knowledge/selection.json first: a JSON file of at most 64 KiB.",
        );
        let meta = std::fs::symlink_metadata(&file).map_err(|_| unreadable)?;
        if !meta.is_file() || meta.len() > 65536 {
            return Err(unreadable);
        }
        let input = std::fs::read(&file).map_err(|_| unreadable)?;
        let selection = serde_json::from_slice(&input).map_err(|_| unreadable)?;
        let head = crate::knowledge_service::curate::source::git(
            root,
            &["rev-parse", "--verify", "HEAD^{commit}"],
        )
        .map_err(|_| ("unavailable", "The checkout has no commit yet."))?;
        Ok(Self {
            input,
            selection,
            head: String::from_utf8_lossy(&head).trim().to_owned(),
        })
    }

    fn digest(&self, base: &str, candidate: &str) -> String {
        let input = blake3::hash(&self.input).to_hex().to_string();
        let bound = [input.as_str(), &self.head, base, candidate].join("\n");
        blake3::hash(bound.as_bytes()).to_hex()[..32].to_owned()
    }

    pub(super) fn save(
        &self,
        scratch: &Path,
        base: &str,
        result: &Value,
    ) -> Result<String, Refusal> {
        let candidate = result["candidate_revision"].as_str().unwrap_or_default();
        let digest = self.digest(base, candidate);
        let record = json!({"selection":result["selection"],"candidate":candidate});
        std::fs::write(scratch.join(format!("{digest}.json")), record.to_string()).map_err(
            |_| {
                (
                    "unavailable",
                    "The preview could not be saved in the scratch directory.",
                )
            },
        )?;
        Ok(digest)
    }

    /// The previewed selection and candidate, only while nothing has changed.
    pub(super) fn load(
        &self,
        scratch: &Path,
        base: &str,
        digest: &str,
    ) -> Result<(Value, String), Refusal> {
        let stale = (
            "stale",
            "No preview matches this digest: the selection, commit or catalogue changed, or the digest is wrong. Preview again.",
        );
        if digest.len() != 32 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(stale);
        }
        let saved = std::fs::read(scratch.join(format!("{digest}.json"))).map_err(|_| stale)?;
        let mut saved: Value = serde_json::from_slice(&saved).map_err(|_| stale)?;
        let candidate = saved["candidate"].as_str().ok_or(stale)?.to_owned();
        if self.digest(base, &candidate) != digest {
            return Err(stale);
        }
        Ok((saved["selection"].take(), candidate))
    }
}
