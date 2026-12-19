//! Bound expensive section parsing. Retain a small set of promising texts,
//! ordered by evidence. No cache survives the current request.

pub(super) const WINDOW: usize = 24;
const MAX_RETAINED: usize = 768 * 1024;
const _: () = assert!(WINDOW >= 5 && WINDOW <= 32 && MAX_RETAINED <= 1024 * 1024);

#[derive(Default)]
pub(super) struct Window {
    entries: Vec<(usize, usize, String)>,
    bytes: usize,
    matched: bool,
    pub frequencies: [usize; 16],
}
impl Window {
    pub fn offer(&mut self, index: usize, path: &str, text: String, q: &str, terms: &[&str]) {
        let lower = if text.is_ascii() {
            text.to_ascii_lowercase()
        } else {
            text.to_lowercase()
        };
        let name = path.to_lowercase();
        let file = name.rsplit('/').next().unwrap_or_default();
        let phrase = lower.contains(q);
        let mut hits = 0;
        let mut score = usize::from(name == q) * 500 + usize::from(phrase) * 200;
        let intro = lower
            .get(..lower.floor_char_boundary(512.min(lower.len())))
            .unwrap_or_default();
        for (i, term) in terms.iter().enumerate() {
            let in_file = file.contains(term);
            let in_body = intro.contains(term);
            if in_file || in_body || lower.contains(term) {
                hits += 1;
                self.frequencies[i] += 1;
                score += 4 + usize::from(in_file) * 2 + usize::from(in_body);
            }
        }
        if score < 200 && hits < terms.len().min(2) {
            return;
        }
        // A broad document can match many unrelated terms by chance. Apply
        // a mild logarithmic penalty only to the nonliteral evidence.
        if score < 200 {
            let length = (text.len() / 2048 + 1).ilog2() as usize;
            score = score * 10 / (10 + length * 2);
        }
        self.matched |= phrase
            && terms.len() >= 2
            && !name
                .split('/')
                .any(|p| matches!(p, "archive" | "historical" | "migrations"))
            && !text
                .lines()
                .take(16)
                .any(|l| l.trim().eq_ignore_ascii_case("scope: historical"));
        let pos = self.entries.partition_point(|(s, _, _)| *s >= score);
        if pos >= WINDOW {
            return;
        }
        self.bytes += text.len();
        self.entries.insert(pos, (score, index, text));
        while self.entries.len() > WINDOW || self.bytes > MAX_RETAINED {
            self.bytes -= self.entries.pop().unwrap().2.len();
        }
    }

    pub fn focused(&self, files: usize) -> bool {
        files >= WINDOW && self.matched
    }

    pub fn finish(self) -> impl Iterator<Item = (usize, String)> {
        // Preserve every exact phrase in the window. After a focused hit,
        // keep a few secondary candidates for alternate navigation hints.
        let focused = self.matched;
        self.entries
            .into_iter()
            .enumerate()
            .take_while(move |(n, (score, _, _))| !focused || *n < 8 || *score >= 200)
            .map(|(_, (_, i, text))| (i, text))
    }
}
