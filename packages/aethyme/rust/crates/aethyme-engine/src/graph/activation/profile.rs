//! Reading an activation map.

use super::*;

pub(super) fn edge_kind_index(kind: &EdgeKind) -> usize {
    match kind {
        EdgeKind::Contains => 0,
        EdgeKind::BelongsTo => 1,
        EdgeKind::Defines => 2,
        EdgeKind::Imports => 3,
        EdgeKind::Calls => 4,
        EdgeKind::References => 5,
        EdgeKind::Documents => 6,
        EdgeKind::Configures => 7,
        EdgeKind::EntrypointFor => 8,
        EdgeKind::Authorizes
        | EdgeKind::ForwardsTo
        | EdgeKind::IssuesCredential
        | EdgeKind::RewritesHeader
        | EdgeKind::StoresCredential
        | EdgeKind::TestedBy
        | EdgeKind::Tests
        | EdgeKind::UsesCredential
        | EdgeKind::ValidatesCredential => 5,
        EdgeKind::Exposes | EdgeKind::InstallsMiddleware => 8,
    }
}

// Edge kind indices: Contains=0, BelongsTo=1, Defines=2, Imports=3, Calls=4,
//                    References=5, Documents=6, Configures=7, EntrypointFor=8

pub fn hormone_profile(kind: &TaskKind) -> HormoneProfile {
    match kind {
        TaskKind::NavigateConfigOwnership => HormoneProfile {
            //           Con   Bel   Def   Imp   Cal   Ref   Doc   Cfg   Ent
            weights: [0.5, 0.5, 0.4, 0.3, 0.2, 0.2, 0.4, 0.95, 0.9],
            decay: 0.55,
            threshold: 0.05,
            max_hops: 4,
        },
        TaskKind::ChangeSymbol => HormoneProfile {
            weights: [0.4, 0.3, 0.6, 0.9, 0.85, 0.7, 0.3, 0.2, 0.2],
            decay: 0.6,
            threshold: 0.05,
            max_hops: 3,
        },
        TaskKind::TraceImpact => HormoneProfile {
            weights: [0.3, 0.3, 0.5, 0.8, 0.9, 0.7, 0.2, 0.4, 0.5],
            decay: 0.55,
            threshold: 0.04,
            max_hops: 4,
        },
        TaskKind::ExplainRepo => HormoneProfile {
            weights: [0.7, 0.5, 0.5, 0.4, 0.3, 0.3, 0.8, 0.6, 0.7],
            decay: 0.5,
            threshold: 0.03,
            max_hops: 5,
        },
        _ => HormoneProfile {
            weights: [0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5],
            decay: 0.5,
            threshold: 0.05,
            max_hops: 3,
        },
    }
}
