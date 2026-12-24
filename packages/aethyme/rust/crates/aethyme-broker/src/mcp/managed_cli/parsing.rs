use super::*;

/// Parsed options: flags, repeated values, positionals.
#[derive(Default)]
pub(super) struct Parsed {
    pub(super) json: bool,
    pub(super) flags: Vec<String>,
    pub(super) values: Vec<(String, String)>,
    pub(super) positionals: Vec<String>,
}

impl Parsed {
    pub(super) fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|flag| flag == name)
    }

    pub(super) fn all(&self, name: &str) -> Vec<String> {
        self.values
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
            .collect()
    }

    pub(super) fn one(&self, name: &str) -> Option<String> {
        self.all(name).pop()
    }
}

pub(super) fn parse(
    args: &[String],
    flags: &[&str],
    valued: &[&str],
    max_positionals: usize,
) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut index = 0;
    while index < args.len() {
        let word = args[index].as_str();
        if word == "--json" {
            parsed.json = true;
        } else if flags.contains(&word) {
            parsed.flags.push(word.to_string());
        } else if valued.contains(&word) {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| format!("{word} needs a value"))?;
            parsed.values.push((word.to_string(), value.clone()));
        } else if word.starts_with('-') {
            return Err(format!("unknown option {word}"));
        } else if parsed.positionals.len() < max_positionals {
            parsed.positionals.push(word.to_string());
        } else {
            return Err(format!("unexpected argument {word}"));
        }
        index += 1;
    }
    Ok(parsed)
}
