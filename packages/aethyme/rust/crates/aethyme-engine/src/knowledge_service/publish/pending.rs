//! What a preview leaves for its confirmation. New records get random IDs, so
//! the previewed selection is kept; the digest binds it to the selection file,
//! the commit, the catalogue revision, the candidate and that kept selection.
use super::*;

pub(super) struct Pending {
    /// The selection file exactly as read.
    pub input: Vec<u8>,
    pub selection: Value,
    pub head: String,
}

impl Pending {
    pub(super) fn read(root: &Path) -> Result<Self, Refusal> {
        let file = root.join(".aethyme/knowledge/selection.json");
        let unreadable = (
            "invalid",
            "Write .aethyme/knowledge/selection.json first: a JSON file.",
        );
        let meta = std::fs::symlink_metadata(&file).map_err(|_| unreadable)?;
        let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
        let what = "bytes in .aethyme/knowledge/selection.json";
        let action = "Select fewer passages or shorten titles.";
        if !meta.is_file() || limits::check(what, size, limits::PUBLISH_BYTES, action).is_err() {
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

    fn digest(&self, base: &str, candidate: &str, kept: &Value) -> String {
        let hash = |bytes: &[u8]| blake3::hash(bytes).to_hex().to_string();
        let (input, kept) = (hash(&self.input), hash(kept.to_string().as_bytes()));
        let bound = [&input, &self.head, base, candidate, &kept].join("\n");
        hash(bound.as_bytes())[..32].to_owned()
    }

    pub(super) fn save(&self, dir: &Path, base: &str, result: &Value) -> Result<String, Refusal> {
        let candidate = result["candidate_revision"].as_str().unwrap_or_default();
        let kept = json!({"selection":result["selection"],"report":{
            "moved":result["moved"],"needs_decision":result["needs_decision"]}});
        let digest = self.digest(base, candidate, &kept);
        let record = json!({"kept":kept,"candidate":candidate});
        previews::save(dir, &digest, record.to_string().as_bytes()).map_err(|_| {
            (
                "unavailable",
                "The preview could not be saved in the Git directory.",
            )
        })?;
        Ok(digest)
    }

    /// The previewed selection, report and candidate, only while nothing has
    /// changed.
    pub(super) fn load(
        &self,
        dir: &Path,
        base: &str,
        digest: &str,
    ) -> Result<(Value, Value, String), Refusal> {
        let stale = (
            "stale",
            "No preview matches this digest: the selection, commit or catalogue changed, or the digest is wrong. Preview again.",
        );
        if digest.len() != 32 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(stale);
        }
        let saved = previews::read(dir, digest).ok_or(stale)?;
        let mut saved: Value = serde_json::from_slice(&saved).map_err(|_| stale)?;
        let candidate = saved["candidate"].as_str().ok_or(stale)?.to_owned();
        let mut kept = saved["kept"].take();
        if self.digest(base, &candidate, &kept) != digest {
            return Err(stale);
        }
        Ok((kept["selection"].take(), kept["report"].take(), candidate))
    }
}
