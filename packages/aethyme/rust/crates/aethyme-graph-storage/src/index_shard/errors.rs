//! Why a shard cannot be encoded or decoded.

use aethyme_graph_schema::NodeIdParseError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexShardEncodeError {
    Json { message: String },
}

impl std::fmt::Display for IndexShardEncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json { message } => {
                write!(f, "index shard encode failed: {message}")
            }
        }
    }
}

impl std::error::Error for IndexShardEncodeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexShardDecodeError {
    Utf8 {
        message: String,
    },
    Json {
        line: usize,
        message: String,
    },
    InvalidNodeId {
        line: usize,
        cause: NodeIdParseError,
    },
}

impl std::fmt::Display for IndexShardDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Utf8 { message } => {
                write!(f, "index shard decode (utf-8) failed: {message}")
            }
            Self::Json { line, message } => {
                write!(f, "index shard decode failed at line {line}: {message}")
            }
            Self::InvalidNodeId { line, cause } => write!(
                f,
                "index shard decode failed at line {line}: invalid \
                 node_id: {cause}"
            ),
        }
    }
}

impl std::error::Error for IndexShardDecodeError {}
