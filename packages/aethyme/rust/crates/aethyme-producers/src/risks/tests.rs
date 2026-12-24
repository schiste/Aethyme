use aethyme_graph_schema::{Node, NodeId};
use aethyme_graph_storage::Fragment;

use super::*;
use aethyme_graph_schema::{
    Callable, Confidence, Edge, EdgeAttributes, File, Function, ParameterSignature, Source,
    SourceRange, Visibility,
};

const REPO: &str = "test-repo";

// ── path_risks ────────────────────────────────────────────────

#[test]
fn path_risks_flags_auth_high() {
    let flags = path_risks("src/auth/login.ts");
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].area, RiskArea::Auth);
    assert_eq!(flags[0].level, RiskLevel::High);
    assert_eq!(flags[0].reason, "authentication boundary");
}

#[test]
fn path_risks_flags_permission_surfaces_high() {
    for path in ["src/permissions/check.ts", "src/rbac/roles.ts"] {
        let flags = path_risks(path);
        assert_eq!(flags.len(), 1, "{path}");
        assert_eq!(flags[0].area, RiskArea::Permissions);
        assert_eq!(flags[0].level, RiskLevel::High);
        assert_eq!(flags[0].reason, "permission boundary");
    }
}

#[test]
fn path_risks_infra_helper_is_low_not_medium() {
    // `infra` + `helper` downgrades to Low; plain infra is Medium.
    let helper = path_risks("infra/helpers/dns.ts");
    assert_eq!(helper[0].area, RiskArea::Infra);
    assert_eq!(helper[0].level, RiskLevel::Low);

    let plain = path_risks("infra/main.tf");
    assert_eq!(plain[0].level, RiskLevel::Medium);
}

#[test]
fn path_risks_stacks_multiple_areas() {
    // A path matching several predicates emits one flag per match.
    let flags = path_risks("services/auth/billing/token_migration.ts");
    // RiskArea mirrors the engine and so deliberately does NOT
    // derive `Hash` — collect into a Vec and membership-test.
    let areas: Vec<RiskArea> = flags.iter().map(|f| f.area.clone()).collect();
    assert!(areas.contains(&RiskArea::Auth));
    assert!(areas.contains(&RiskArea::Secrets)); // "token"
    assert!(areas.contains(&RiskArea::Migrations));
    assert!(areas.contains(&RiskArea::Billing));
}

#[test]
fn path_risks_clean_path_is_empty() {
    assert!(path_risks("src/utils/format.ts").is_empty());
}

// ── shared_core_risks ─────────────────────────────────────────

/// Build an importer fragment: a `File` node for `src_path` plus
/// `count` `Imports` edges all pointing at distinct importer files
/// → the single `dst_path` File. We mint distinct *source* File
/// nodes (one per edge) so in-degree counts distinct importers.
fn importer_fragment(dst_path: &str, src_paths: &[&str]) -> Fragment {
    let dst = File::new(REPO, dst_path, "typescript", 100, "h").expect("dst node");
    let dst_id = dst.id().clone();

    let mut nodes: Vec<Node> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    for src_path in src_paths {
        let src = File::new(REPO, src_path, "typescript", 100, "h").expect("src node");
        let edge = Edge::new(
            src.id().clone(),
            dst_id.clone(),
            EdgeAttributes::Imports {
                import_path: (*src_path).into(),
                is_namespace: true,
                is_default: false,
                is_named: false,
            },
            Source::Code,
            Confidence::FULL,
        );
        nodes.push(src.into());
        edges.push(edge);
    }
    // Carry the dst File node here too so file_id_to_path resolves
    // the scope to a path rather than the raw id.
    nodes.push(dst.into());
    Fragment::new("imports.ts", nodes, edges).expect("fragment")
}

#[test]
fn shared_core_below_low_threshold_is_silent() {
    // in-degree 2 (< LOW=3) → no flag.
    let frag = importer_fragment("core/db.ts", &["a.ts", "b.ts"]);
    assert!(shared_core_risks(&[frag]).is_empty());
}

#[test]
fn shared_core_at_low_threshold_is_low() {
    // in-degree 3 (== LOW, < HIGH) → Low / moderate coupling.
    let frag = importer_fragment("core/db.ts", &["a.ts", "b.ts", "c.ts"]);
    let flags = shared_core_risks(&[frag]);
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].area, RiskArea::SharedCore);
    assert_eq!(flags[0].level, RiskLevel::Low);
    assert_eq!(flags[0].scope, "core/db.ts");
    assert_eq!(flags[0].reason, "imported by 3 files (moderate coupling)");
}

#[test]
fn shared_core_at_high_threshold_is_medium() {
    // in-degree 5 (== HIGH) → Medium / shared core.
    let frag = importer_fragment("core/db.ts", &["a.ts", "b.ts", "c.ts", "d.ts", "e.ts"]);
    let flags = shared_core_risks(&[frag]);
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].level, RiskLevel::Medium);
    assert_eq!(flags[0].reason, "imported by 5 files (shared core)");
}

#[test]
fn shared_core_counts_distinct_importers_not_edges() {
    // Two edges from the SAME importer collapse to in-degree 1.
    let frag = importer_fragment("core/db.ts", &["a.ts", "a.ts"]);
    assert!(shared_core_risks(&[frag]).is_empty());
}

#[test]
fn shared_core_ignores_non_file_import_targets() {
    // An Imports edge to a Function node must not be counted.
    let func = Function::new(
        REPO,
        "lib.ts",
        "helper",
        "fn helper()",
        Vec::<ParameterSignature>::new(),
        None,
        SourceRange::new(1, 1).unwrap(),
        Visibility::Public,
        true,
    )
    .expect("fn node");
    let func_id = func.id().clone();

    let mut nodes: Vec<Node> = vec![func.into()];
    let mut edges: Vec<Edge> = Vec::new();
    for src in ["a.ts", "b.ts", "c.ts"] {
        let s = File::new(REPO, src, "typescript", 1, "h").unwrap();
        edges.push(Edge::new(
            s.id().clone(),
            func_id.clone(),
            EdgeAttributes::Imports {
                import_path: src.into(),
                is_namespace: false,
                is_default: false,
                is_named: true,
            },
            Source::Code,
            Confidence::FULL,
        ));
        nodes.push(s.into());
    }
    let frag = Fragment::new("imports.ts", nodes, edges).unwrap();
    assert!(shared_core_risks(&[frag]).is_empty());
}

// ── destructive_risks ─────────────────────────────────────────

/// Build a fragment whose source file carries the named functions.
fn fn_fragment(file_path: &str, fn_names: &[&str]) -> Fragment {
    let mut nodes: Vec<Node> = Vec::new();
    for name in fn_names {
        let func = Function::new(
            REPO,
            file_path,
            name,
            &format!("fn {name}()"),
            Vec::<ParameterSignature>::new(),
            None,
            SourceRange::new(1, 1).unwrap(),
            Visibility::Public,
            true,
        )
        .expect("fn node");
        nodes.push(func.into());
    }
    Fragment::new(file_path, nodes, vec![]).expect("fragment")
}

#[test]
fn destructive_flags_matching_function_names() {
    let frag = fn_fragment("db/users.ts", &["deleteUser", "fetchUser"]);
    let flags = destructive_risks(&[frag]);
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].area, RiskArea::Destructive);
    assert_eq!(flags[0].level, RiskLevel::Medium);
    assert_eq!(flags[0].scope, "db/users.ts");
    // Only the destructive name appears in the reason.
    assert_eq!(flags[0].reason, "destructive operations: deleteUser");
}

#[test]
fn destructive_matches_every_pattern() {
    // One function per pattern, all in one file → all listed.
    let names = [
        "deleteIt",
        "dropTable",
        "destroyAll",
        "removeKey",
        "truncateLog",
        "resetState",
        "purgeCache",
        "wipeDisk",
    ];
    let frag = fn_fragment("ops.ts", &names);
    let flags = destructive_risks(&[frag]);
    assert_eq!(flags.len(), 1);
    // Every pattern matched → 8 names joined.
    assert_eq!(flags[0].reason.matches(", ").count(), 7);
}

#[test]
fn destructive_clean_file_is_silent() {
    let frag = fn_fragment("ops.ts", &["fetch", "render", "compute"]);
    assert!(destructive_risks(&[frag]).is_empty());
}
