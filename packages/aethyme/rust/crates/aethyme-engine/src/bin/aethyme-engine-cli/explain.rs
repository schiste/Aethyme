//! Writing a map into the graph store.

pub(super) fn print_explanation(pack: &aethyme_engine::context_pack::ContextPack) {
    let overview = &pack.overview;
    println!("Task: {}", pack.task.raw);
    println!("Languages: {}", pack.summary.snapshot.languages.join(", "));
    println!(
        "Top-level directories: {}",
        pack.summary.snapshot.top_level_dirs.join(", ")
    );
    println!("Files indexed: {}", pack.summary.files_count);
    println!("Functions indexed: {}", pack.summary.functions_count);
    println!("Classes indexed: {}", pack.summary.classes_count);
    println!("Docs indexed: {}", pack.summary.docs_count);
    println!("Configs indexed: {}", pack.summary.configs_count);
    if let Some(readme) = &pack.summary.snapshot.readme_path {
        println!("README: {readme}");
    }
    if !overview.code_areas.is_empty() {
        println!("Code areas: {}", overview.code_areas.join(", "));
    }
    if !overview.reference_areas.is_empty() {
        println!("Reference areas: {}", overview.reference_areas.join(", "));
    }
    if !overview.subareas.is_empty() {
        println!("Key subareas: {}", overview.subareas.join(", "));
    }
    if !overview.key_configs.is_empty() {
        println!("Key configs: {}", overview.key_configs.join(", "));
    }
    if !overview.entrypoints.is_empty() {
        println!("Entrypoints: {}", overview.entrypoints.join(", "));
    }
    if !overview.representative_code_files.is_empty() {
        println!(
            "Representative code: {}",
            overview.representative_code_files.join(", ")
        );
    }
    if !overview.representative_docs.is_empty() {
        println!(
            "Representative docs: {}",
            overview.representative_docs.join(", ")
        );
    }
    println!("\nNavigation order:");
    for step in &pack.navigation_order {
        println!("- {step}");
    }
    if !pack.risk_flags.is_empty() {
        println!("\nHigh-risk areas:");
        for risk in &pack.risk_flags {
            println!("- {} ({:?}): {}", risk.scope, risk.area, risk.reason);
        }
    }
    if !pack.out_of_scope.areas.is_empty() {
        println!("\nOut of scope:");
        for area in &pack.out_of_scope.areas {
            println!("- {}: {}", area.value, area.reason);
        }
    }
}
