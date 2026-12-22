//! A small reading of a shell command line: enough to know which directory a
//! `git` command would run in, and to know when that cannot be told.

mod expansion;
mod words;

use words::Reader;

/// One word after quotes and variables are resolved; `None` when it depends
/// on something this reader cannot know (an unset variable, `$(...)`).
pub(super) type Word = Option<String>;

/// The words of one simple command and how many subshells enclose it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Segment {
    pub words: Vec<Word>,
    pub depth: usize,
}

/// Split `command` into simple commands. Quoted separators, comments and
/// here-document bodies are text, never commands. `home` is what `~` and
/// `$HOME` stand for.
pub(super) fn segments(command: &str, home: Option<&str>) -> Vec<Segment> {
    let mut reader = Reader::default();
    if let Some(home) = home {
        reader
            .variables
            .insert("HOME".to_string(), Some(home.to_string()));
    }
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let text: String = chars.by_ref().take_while(|c| *c != '\'').collect();
                reader.push(&text);
            }
            '"' => reader.double_quoted(&mut chars),
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(escaped) => reader.push(escaped.encode_utf8(&mut [0; 4])),
            },
            '$' => reader.expand(&mut chars),
            '~' if reader.word.is_none()
                && chars.peek().is_none_or(|c| *c == '/' || c.is_whitespace()) =>
            {
                match home {
                    Some(home) => reader.push(home),
                    None => reader.unreadable(),
                }
            }
            '`' => {
                chars.by_ref().find(|c| *c == '`');
                reader.unreadable();
            }
            '#' if reader.word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '<' if chars.next_if_eq(&'<').is_some() => {
                reader.end_word();
                if chars.next_if_eq(&'<').is_none() {
                    reader.heredoc(&mut chars);
                }
            }
            '\n' => {
                reader.end_segment();
                reader.skip_heredocs(&mut chars);
            }
            ';' | '|' | '&' => reader.end_segment(),
            '(' => {
                reader.end_segment();
                reader.current.depth += 1;
            }
            ')' => {
                reader.end_segment();
                reader.current.depth = reader.current.depth.saturating_sub(1);
                // An empty command marks the return, so that a subshell
                // opened next does not inherit this one's directory.
                let depth = reader.current.depth;
                reader.segments.push(Segment {
                    words: Vec::new(),
                    depth,
                });
            }
            c if c.is_whitespace() => reader.end_word(),
            c => reader.push(c.encode_utf8(&mut [0; 4])),
        }
    }
    reader.end_segment();
    reader.segments
}

/// `NAME=value`, when `word` is an assignment.
pub(super) fn assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some((name, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_resolved_only_where_the_shell_would() {
        for (command, home, expected) in [
            ("cd ~/a", Some("/h"), Some("/h/a")),
            ("cd ~", Some("/h"), Some("/h")),
            ("cd \"$HOME/a\"", Some("/h"), Some("/h/a")),
            ("cd '~/a'", Some("/h"), Some("~/a")),
            ("cd a~", Some("/h"), Some("a~")),
            ("cd ~other/a", Some("/h"), Some("~other/a")),
            ("cd ~/a", None, None),
            ("cd $HOME", None, None),
        ] {
            let read = segments(command, home);
            assert_eq!(read[0].words[1].as_deref(), expected, "{command}");
        }
    }
}
