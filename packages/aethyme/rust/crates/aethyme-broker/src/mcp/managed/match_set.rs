use super::*;

impl MatchSet {
    /// Host entries marked managed. Repository entries never are.
    pub fn from_loaded(loaded: &Loaded) -> Self {
        let entries = loaded
            .entries
            .iter()
            .filter(|entry| entry.scope == Scope::Host)
            .filter_map(|entry| {
                entry.managed.as_ref().map(|spec| {
                    let (version, argv_args) = MatchEntry::argv_facts(&entry.argv);
                    MatchEntry {
                        name: entry.name.clone(),
                        packages: spec.match_packages.clone(),
                        executables: spec.match_executables.clone(),
                        repair: spec.repair,
                        args: spec.args,
                        version,
                        base_args: match spec.args {
                            ArgsMode::Caller => spec.base_args.clone(),
                            ArgsMode::Pinned => argv_args,
                        },
                        replaceable: replaceable_spec(&entry.argv),
                    }
                })
            })
            .collect();
        Self { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every executable name some entry matches, sorted and unique.
    pub fn executables(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .entries
            .iter()
            .flat_map(|entry| entry.executables.iter().cloned())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn find(&self, name: &str) -> Option<&MatchEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }
}
