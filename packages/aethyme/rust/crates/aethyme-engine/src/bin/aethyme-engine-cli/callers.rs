//! The text and graph caller search.

use super::*;

pub(super) fn callers_command(args: &[String]) -> Result<(), String> {
    let repo = read_option(args, "--repo")?;
    let symbol_name = read_option(args, "--symbol")?;
    let canonical = PathBuf::from(&repo)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let store = GraphStore::open_read_only(&canonical).map_err(|e| e.to_string())?;

    // Step 1: grep -rl to find files containing the symbol name
    let grep_output = std::process::Command::new("grep")
        .args([
            "-rl",
            "--include=*",
            "--exclude-dir=.git",
            "--exclude-dir=node_modules",
            "--exclude-dir=vendor",
            "--exclude-dir=.aethyme",
            &symbol_name,
        ])
        .arg(canonical.as_os_str())
        .output()
        .map_err(|e| format!("grep failed: {}", e))?;

    let grep_stdout = String::from_utf8_lossy(&grep_output.stdout);
    let repo_prefix = format!("{}/", canonical.display());
    let found_files: Vec<String> = grep_stdout
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.strip_prefix(&repo_prefix).unwrap_or(l).to_string())
        .collect();

    if !found_files.is_empty() {
        // Step 2: For each file, query the graph for files that import it
        let mut search_set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for f in &found_files {
            search_set.insert(f.clone());
            if let Ok(edges) = store.neighbors(f, NeighborDirection::Incoming, None) {
                for edge in &edges {
                    if let Some(p) = file_path_from_id(edge.other.as_str()) {
                        search_set.insert(p);
                    }
                }
            }
        }

        // Step 3: grep -n the symbol name in all search set files
        let abs_files: Vec<String> = search_set
            .iter()
            .map(|f| format!("{}{}", repo_prefix, f))
            .filter(|p| std::path::Path::new(p).exists())
            .collect();

        if !abs_files.is_empty() {
            let mut grep_cmd = std::process::Command::new("grep");
            grep_cmd.args(["-n", &symbol_name]);
            for f in &abs_files {
                grep_cmd.arg(f);
            }
            let result = grep_cmd
                .output()
                .map_err(|e| format!("grep failed: {}", e))?;
            let result_stdout = String::from_utf8_lossy(&result.stdout);
            for line in result_stdout.lines() {
                let relative = line.strip_prefix(&repo_prefix).unwrap_or(line);
                println!("{}", relative);
            }
        }
    }
    Ok(())
}
