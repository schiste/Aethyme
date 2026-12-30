//! Documentation the search ranked, reported beside the source files.

use super::*;

/// Passages named per search. Where the documentation is what answers the
/// request, the first two hold the document for 85% of 54 development
/// questions; the eight hints, where source ranks above documentation, for 9%.
const MAX_DOCUMENTS: usize = 2;

/// Lines of a document where the request's terms meet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DocumentPassage {
    pub path: String,
    pub line: u32,
    pub end_line: u32,
}

/// The best passages among `ranked` files and their scores, compared with
/// each other only: the weight that places documentation below source is
/// divided out.
pub(super) fn best_documents<'a>(
    ranked: impl Iterator<Item = (f64, &'a ScannedFile)>,
    wants: RoleWants,
    idf: &[f64],
) -> Vec<DocumentPassage> {
    let mut found = ranked
        .filter(|(_, file)| file.role == PathRole::Docs)
        .map(|(score, file)| (score / wants.weight(file.role, file.retired), file))
        .collect::<Vec<_>>();
    // Stable, so equal scores keep the order of the ranking.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found
        .into_iter()
        .filter_map(|(_, file)| {
            let (line, end_line, ..) = best_window(&file.lines, idf)?;
            Some(DocumentPassage {
                path: file.path.clone(),
                line,
                end_line,
            })
        })
        .take(MAX_DOCUMENTS)
        .collect()
}
