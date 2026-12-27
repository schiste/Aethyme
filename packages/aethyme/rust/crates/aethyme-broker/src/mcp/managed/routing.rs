use super::*;

impl MatchSet {
    /// The managed entry `argv` starts, if any. The first entry in file
    /// order wins when several match.
    pub fn managed_match(&self, argv: &[String]) -> Option<ManagedMatch> {
        if self.entries.is_empty() {
            return None;
        }
        let invocation = classify(argv, 0);
        self.match_invocation(&invocation)
    }

    /// Whether and how a match is started through `connect`.
    pub fn route(&self, found: &ManagedMatch) -> Route {
        if found
            .caller_args
            .iter()
            .any(|arg| INTERACTIVE_ARGUMENTS.contains(&arg.as_str()))
        {
            return Route::Decline("interactive_arguments");
        }
        let Some(entry) = self.find(&found.name) else {
            return Route::Decline("unknown_entry");
        };
        let caller_version = found.caller_spec.as_deref().and_then(package_version);
        if let (Some(pinned), Some(asked)) = (&entry.version, &caller_version)
            && pinned != asked
        {
            return Route::Decline("version_differs");
        }
        // A caller pinning a version the entry cannot take (no package spec
        // to replace) would silently get another version: leave it alone.
        if entry.version.is_none()
            && !entry.replaceable
            && caller_version
                .as_deref()
                .is_some_and(|version| version != "latest")
        {
            return Route::Decline("version_differs");
        }
        match entry.args {
            ArgsMode::Pinned if found.caller_args == entry.base_args => Route::Connect {
                caller_args: Vec::new(),
                caller_package: None,
            },
            ArgsMode::Pinned => Route::Decline("arguments_differ"),
            ArgsMode::Caller => Route::Connect {
                caller_args: found.caller_args.clone(),
                caller_package: if entry.version.is_none()
                    && caller_version
                        .as_deref()
                        .is_some_and(|version| version != "latest")
                {
                    found.caller_spec.clone()
                } else {
                    None
                },
            },
        }
    }
}
