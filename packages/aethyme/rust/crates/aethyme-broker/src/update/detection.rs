//! How the running binary was installed.

use super::*;

pub fn detect_installation(executable: &Path) -> InstallationProvenance {
    let executable = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());
    if let Some((receipt_path, receipt)) = find_receipt(&executable)
        && receipt.validate().is_ok()
        && fs::canonicalize(&receipt.router_path).ok().as_ref() == Some(&executable)
    {
        return InstallationProvenance {
            method: InstallationMethod::Installer,
            router_path: receipt.router_path,
            engine_path: Some(receipt.engine_path),
            managed_root: Some(receipt.managed_root),
            receipt_path: Some(receipt_path),
            manager_command: None,
            explanation: "installer receipt owns the paired binary layout".into(),
        };
    }

    let parent = executable.parent().unwrap_or(Path::new(""));
    let engine = parent.join("aethyme-engine-cli");
    if is_homebrew_cellar_path(&executable) {
        return InstallationProvenance {
            method: InstallationMethod::Homebrew,
            router_path: executable,
            engine_path: engine.is_file().then_some(engine),
            managed_root: None,
            receipt_path: None,
            manager_command: Some("brew upgrade aethyme".into()),
            explanation: "executable resolves inside Homebrew's Cellar".into(),
        };
    }
    if is_cargo_bin_path(&executable) {
        return InstallationProvenance {
            method: InstallationMethod::Cargo,
            router_path: executable,
            engine_path: engine.is_file().then_some(engine),
            managed_root: None,
            receipt_path: None,
            manager_command: Some(
                "cargo install --locked --path packages/aethyme/rust/crates/aethyme-cli && cargo install --locked --path packages/aethyme/rust/crates/aethyme-engine".into(),
            ),
            explanation: "executable resolves inside Cargo's bin directory".into(),
        };
    }
    if engine.is_file() {
        return InstallationProvenance {
            method: InstallationMethod::ManualArchive,
            router_path: executable,
            engine_path: Some(engine),
            managed_root: None,
            receipt_path: None,
            manager_command: None,
            explanation: "unmanaged sibling binary found beside the router".into(),
        };
    }
    InstallationProvenance {
        method: InstallationMethod::Unknown,
        router_path: executable,
        engine_path: None,
        managed_root: None,
        receipt_path: None,
        manager_command: None,
        explanation: "no Homebrew, installer, Cargo, or paired-archive provenance found".into(),
    }
}

pub(super) fn find_receipt(executable: &Path) -> Option<(PathBuf, InstallReceipt)> {
    for ancestor in executable.ancestors().take(6) {
        let path = ancestor.join(INSTALL_RECEIPT_FILENAME);
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).ok()?;
        let receipt = serde_json::from_slice(&bytes).ok()?;
        return Some((path, receipt));
    }
    None
}

fn is_homebrew_cellar_path(path: &Path) -> bool {
    let components = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>();
    components
        .windows(2)
        .any(|pair| pair[0].eq_ignore_ascii_case("cellar") && pair[1] == "aethyme")
}

fn is_cargo_bin_path(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if let Some(cargo_home) = std::env::var_os("CARGO_HOME")
        && parent == PathBuf::from(cargo_home).join("bin")
    {
        return true;
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .is_some_and(|home| parent == home.join(".cargo/bin"))
}
