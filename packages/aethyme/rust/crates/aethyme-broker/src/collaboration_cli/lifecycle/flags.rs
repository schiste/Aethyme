//! Flag parsing shared by the lifecycle commands.

use super::*;

impl<'a> Flags<'a> {
    pub(in super::super) fn parse(
        rest: &[&'a str],
        allowed: &[&str],
        repeated: &[&str],
    ) -> Result<Self, Failure> {
        if rest.len() > MAX_ARGUMENTS || !rest.len().is_multiple_of(2) {
            return Err(Failure::usage("expected a finite set of flag/value pairs"));
        }
        let mut values = BTreeMap::<&str, Vec<&str>>::new();
        for pair in rest.as_chunks::<2>().0 {
            let (flag, value) = (pair[0], pair[1]);
            if !allowed.contains(&flag)
                || value.trim().is_empty()
                || value.starts_with("--")
                || value.len() > 4096
                || value.contains('\0')
            {
                return Err(Failure::usage("unknown flag or invalid flag value"));
            }
            let entry = values.entry(flag).or_default();
            if !entry.is_empty() && !repeated.contains(&flag) {
                return Err(Failure::usage(format!("duplicate flag {flag}")));
            }
            entry.push(value);
        }
        Ok(Self(values))
    }

    pub(in super::super) fn one(&self, name: &str) -> Result<&'a str, Failure> {
        self.0
            .get(name)
            .and_then(|v| v.first())
            .copied()
            .ok_or_else(|| Failure::usage(format!("{name} is required")))
    }

    pub(super) fn many(&self, name: &str) -> Vec<&'a str> {
        self.0.get(name).cloned().unwrap_or_default()
    }
}
