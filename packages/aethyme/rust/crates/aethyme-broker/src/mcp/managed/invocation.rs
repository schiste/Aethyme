use super::*;

impl MatchSet {
    pub(super) fn match_invocation(&self, invocation: &Invocation) -> Option<ManagedMatch> {
        let found = |entry: &MatchEntry,
                     kind: &'static str,
                     matched: &str,
                     launcher: Option<&'static str>,
                     rest: &[String],
                     spec: Option<&String>| ManagedMatch {
            name: entry.name.clone(),
            kind,
            matched: matched.to_string(),
            launcher,
            repair: entry.repair,
            caller_args: rest.to_vec(),
            caller_spec: spec.cloned(),
        };
        match invocation {
            Invocation::Connect | Invocation::Unknown => None,
            Invocation::Direct { program, rest } => self
                .entries
                .iter()
                .find(|entry| entry.executables.iter().any(|name| name == program))
                .map(|entry| {
                    found(
                        entry,
                        "executable",
                        program.as_str(),
                        None,
                        rest.as_slice(),
                        None,
                    )
                }),
            Invocation::Launch {
                launcher,
                packages,
                bin: None,
                rest,
            } => {
                let spec = packages.first()?;
                let name = package_name(spec)?;
                self.entries
                    .iter()
                    .find(|entry| entry.packages.contains(&name))
                    .map(|entry| {
                        found(
                            entry,
                            "package",
                            &name,
                            Some(*launcher),
                            rest.as_slice(),
                            Some(spec),
                        )
                    })
            }
            Invocation::Launch {
                launcher,
                packages,
                bin: Some(bin),
                rest,
            } => {
                // A named binary matches only by name: one listed in
                // match_executables, or one equal to the unscoped package
                // name when that package is the only one the call installs
                // (`npx -p P P`, `pnpm exec P`). A scoped package's last
                // segment is never taken for its binary.
                if let Some(entry) = self
                    .entries
                    .iter()
                    .find(|entry| entry.executables.iter().any(|name| name == bin))
                {
                    return Some(found(
                        entry,
                        "executable",
                        bin.as_str(),
                        Some(*launcher),
                        rest.as_slice(),
                        None,
                    ));
                }
                if packages.len() > 1 || bin.starts_with('@') {
                    return None;
                }
                if let Some(spec) = packages.first() {
                    let name = package_name(spec)?;
                    if &name != bin {
                        return None;
                    }
                }
                self.entries
                    .iter()
                    .find(|entry| entry.packages.contains(bin))
                    .map(|entry| {
                        found(
                            entry,
                            "package",
                            bin.as_str(),
                            Some(*launcher),
                            rest.as_slice(),
                            packages.first(),
                        )
                    })
            }
        }
    }
}
