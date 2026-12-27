//! The `click.confirm` prompt.

pub(super) enum Confirmation {
    Yes,
    No,
    Aborted,
}

/// `click.confirm(text)` with `default=False`: prompt on stdout without
/// a newline, accept y/yes/n/no case-insensitively, treat empty input
/// as the default, re-prompt on anything else, and abort on EOF.
pub(super) fn confirm(text: &str) -> Confirmation {
    let stdin = std::io::stdin();
    let mut handle = stdin.lock();
    loop {
        print!("{text} [y/N]: ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        match handle.read_line(&mut line) {
            Ok(0) | Err(_) => return Confirmation::Aborted,
            Ok(_) => {}
        }
        match line.trim_end_matches(['\n', '\r']).to_lowercase().trim() {
            "y" | "yes" => return Confirmation::Yes,
            "n" | "no" => return Confirmation::No,
            "" => return Confirmation::No, // default=False
            _ => println!("Error: invalid input"),
        }
    }
}

use std::io::{BufRead, Write};
