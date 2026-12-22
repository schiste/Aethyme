//! Quotes, variables and here-documents.

use std::iter::Peekable;
use std::str::Chars;

use super::words::Reader;

impl Reader {
    pub(super) fn double_quoted(&mut self, chars: &mut Peekable<Chars<'_>>) {
        self.push("");
        while let Some(c) = chars.next() {
            match c {
                '"' => return,
                '\\' => {
                    let escaped = chars.next().unwrap_or('\\');
                    if !matches!(escaped, '"' | '\\' | '$' | '`') {
                        self.push("\\");
                    }
                    self.push(escaped.encode_utf8(&mut [0; 4]));
                }
                '$' => self.expand(chars),
                '`' => {
                    chars.by_ref().find(|c| *c == '`');
                    self.unreadable();
                }
                c => self.push(c.encode_utf8(&mut [0; 4])),
            }
        }
    }

    /// Resolve what follows a `$`. Only plain names assigned earlier in the
    /// command are known.
    pub(super) fn expand(&mut self, chars: &mut Peekable<Chars<'_>>) {
        let name: String = match chars.peek() {
            Some('{') => {
                chars.next();
                chars.by_ref().take_while(|c| *c != '}').collect()
            }
            Some('(') => {
                let mut open = 0usize;
                for c in chars.by_ref() {
                    match c {
                        '(' => open += 1,
                        ')' => open -= 1,
                        _ => {}
                    }
                    if open == 0 {
                        break;
                    }
                }
                String::new()
            }
            _ => std::iter::from_fn(|| chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_'))
                .collect(),
        };
        match self.variables.get(&name).cloned().flatten() {
            Some(value) => self.push(&value),
            None => self.unreadable(),
        }
    }

    pub(super) fn heredoc(&mut self, chars: &mut Peekable<Chars<'_>>) {
        while chars.next_if(|c| matches!(c, '-' | ' ' | '\t')).is_some() {}
        let delimiter: String =
            std::iter::from_fn(|| chars.next_if(|c| !c.is_whitespace() && !";|&)".contains(*c)))
                .filter(|c| !matches!(c, '\'' | '"' | '\\'))
                .collect();
        self.heredocs.push(delimiter);
    }

    pub(super) fn skip_heredocs(&mut self, chars: &mut Peekable<Chars<'_>>) {
        for delimiter in std::mem::take(&mut self.heredocs) {
            while chars.peek().is_some() {
                let line: String = chars.by_ref().take_while(|c| *c != '\n').collect();
                if line.trim_start_matches('\t') == delimiter {
                    break;
                }
            }
        }
    }
}
