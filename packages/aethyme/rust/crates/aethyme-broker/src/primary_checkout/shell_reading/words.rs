//! Collecting characters into words, and words into commands.

use std::collections::HashMap;

use super::{Segment, Word, assignment};

#[derive(Default)]
pub(super) struct Reader {
    pub(super) segments: Vec<Segment>,
    pub(super) current: Segment,
    /// The word being read, if one has started.
    pub(super) word: Option<Word>,
    /// Whether that word assigns a value this reader cannot know.
    pub(super) unknown_assignment: bool,
    /// Values assigned earlier in the same command line.
    pub(super) variables: HashMap<String, Word>,
    pub(super) heredocs: Vec<String>,
}

impl Reader {
    pub(super) fn push(&mut self, text: &str) {
        if let Some(word) = self.word.get_or_insert_with(|| Some(String::new())) {
            word.push_str(text);
        }
    }

    /// Mark the current word unknown. An assignment keeps its name, so the
    /// variable is known to be unknown.
    pub(super) fn unreadable(&mut self) {
        if let Some(Some(text)) = &self.word
            && let Some((name, _)) = assignment(text)
        {
            self.variables.insert(name.to_string(), None);
            self.unknown_assignment = true;
        }
        self.word = Some(None);
    }

    pub(super) fn end_word(&mut self) {
        let unknown_assignment = std::mem::take(&mut self.unknown_assignment);
        if let Some(word) = self.word.take() {
            // Before the command name, an assignment is not one of its words.
            let before_command = self.current.words.iter().all(|word| {
                word.as_deref()
                    .is_some_and(|text| assignment(text).is_some())
            });
            if !(unknown_assignment && before_command) {
                self.current.words.push(word);
            }
        }
    }

    /// Close the command. Assignments with no command after them stay set
    /// for the commands that follow.
    pub(super) fn end_segment(&mut self) {
        self.end_word();
        let depth = self.current.depth;
        let words = std::mem::take(&mut self.current.words);
        let assigned = words
            .strip_prefix(&[Some("export".to_string())])
            .unwrap_or(&words);
        let pairs: Vec<_> = assigned
            .iter()
            .map_while(|word| assignment(word.as_deref()?))
            .collect();
        if pairs.len() == assigned.len() {
            for (name, value) in pairs {
                self.variables
                    .insert(name.to_string(), Some(value.to_string()));
            }
        }
        if !words.is_empty() {
            self.segments.push(Segment { words, depth });
        }
    }
}
