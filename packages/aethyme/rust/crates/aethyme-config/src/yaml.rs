//! Strict YAML 1.2 subset to `toml::Value`.
//!
//! Parsing happens in two passes over one text. The typed pass (noyalib's
//! loader, YAML 1.2 core schema, duplicate keys as errors, merge keys left as
//! ordinary keys so they can be refused, alias expansion capped) produces the
//! value. The lossless CST pass supplies what the typed value cannot: key and
//! value spans for diagnostics, the tags and non-string keys the typed value
//! has already resolved away, and the source text of an integer that the
//! loader widened to a float.

use crate::locate::{LineIndex, Location};
use crate::{
    ConfigSourceError, ConfigSpans, YAML_ALIAS_EXPANSION_CAP, YAML_NODE_CAP, join_index_path,
    join_key_path,
};
use noyalib::cst::{GreenChild, GreenNode, SyntaxKind};
use noyalib::{DuplicateKeyPolicy, MergeKeyPolicy, ParserConfig};
use std::path::Path;

mod context;
mod convert;
mod loader;
mod scalar;
mod syntax;

use context::{is_trivia, root_value_location};
#[cfg(test)]
use convert::convert_value;
use convert::{convert_mapping, strip_node_properties};
use loader::loader_error;
use scalar::{parse_core_integer, plain_scalar_type};
use syntax::check_syntax;

const MERGE_KEY_MESSAGE: &str =
    "YAML merge keys (`<<`) are not accepted; repeat the keys or alias the whole value";

/// Largest YAML configuration file accepted, in bytes.
const MAX_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;

fn parser_config() -> ParserConfig {
    ParserConfig::new()
        .duplicate_key_policy(DuplicateKeyPolicy::Error)
        .merge_key_policy(MergeKeyPolicy::AsOrdinary)
        .max_alias_expansions(YAML_ALIAS_EXPANSION_CAP)
        .max_nodes(YAML_NODE_CAP)
        .max_depth(64)
        .max_document_length(MAX_DOCUMENT_BYTES)
        .max_total_scalar_bytes(MAX_DOCUMENT_BYTES * 4)
}

struct Context<'a> {
    path: &'a Path,
    text: &'a str,
    index: LineIndex<'a>,
    document: noyalib::cst::Document,
    spans: ConfigSpans,
}

pub(crate) fn parse_yaml(
    path: &Path,
    text: &str,
) -> Result<(toml::Value, ConfigSpans), ConfigSourceError> {
    let index = LineIndex::new(text);
    let value: noyalib::Value = noyalib::from_str_with_config(text, &parser_config())
        .map_err(|error| loader_error(path, &error))?;
    let document =
        noyalib::cst::parse_document(text).map_err(|error| loader_error(path, &error))?;
    let mut context = Context {
        path,
        text,
        index,
        document,
        spans: ConfigSpans::default(),
    };
    check_syntax(&context, &context.document.syntax().clone(), 0)?;
    let table = match value {
        noyalib::Value::Null => {
            if let Some(location) = root_value_location(&context) {
                return Err(context.error(
                    Some(location),
                    "",
                    "yaml_null",
                    "null is not accepted at the top level; use an empty document for an empty configuration",
                ));
            }
            toml::Table::new()
        }
        noyalib::Value::Mapping(mapping) => convert_mapping(&mut context, mapping, "", "")?,
        _ => {
            return Err(context.error(
                Some(Location { line: 1, column: 1 }),
                "",
                "config_not_a_table",
                "the top level of a configuration file must be a mapping",
            ));
        }
    };
    Ok((toml::Value::Table(table), context.spans))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoreInteger {
    NotInteger,
    InRange(i64),
    OutOfRange,
}

#[cfg(test)]
mod tests;
