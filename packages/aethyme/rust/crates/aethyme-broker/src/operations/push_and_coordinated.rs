use super::redaction::{add_failure_stderr, redacted_failure_stderr};
use super::*;

mod classify_push;
mod create_observation;
mod create_plan;
mod create_watermark;
mod created_url;
mod entry;
mod exact_push;
mod failed_create;
mod failed_push;
mod failed_write;
mod foreign_branches;
mod gh_arguments;
mod gh_command;
mod gh_files;
mod gh_labels;
mod gh_ref_write;
mod gh_topology;
mod inspect_push;
mod label_refusal;
mod merge_advice;
mod merge_cleanup;
mod observing;
mod operations_reads;
mod own_branch;
mod owner_gone;
mod parse_trace;
mod paths;
mod planning_fields;
mod post_merge;
mod publish;
mod push_refusal;
mod push_sources;
mod reconcile;
mod redaction_clusters;
mod redaction_command;
mod redaction_github;
mod redaction_parts;
mod redaction_urls;
mod refusal;
mod remote_contact;
mod repeatable_fetch;
mod rescue_rows;
mod session_push;
mod session_push_inner;
#[cfg(test)]
mod tests;
mod timed_out_push;
mod tools;
mod transfer_trace;
mod unsent;
mod unstarted;

use classify_push::classify_exact_push_observation;
use create_observation::classify_create_observation;
pub(super) use create_observation::provider_command;
use create_observation::provider_executable;
use create_plan::CREATE_OBSERVATION_LIMIT;
use create_plan::CreatePlan;
use create_plan::CreatePlanning;
use create_plan::plan_github_create;
use create_watermark::github_list_within;
use create_watermark::observe_create_watermark;
#[cfg(test)]
use create_watermark::parse_github_listing;
#[cfg(test)]
use created_url::created_resource_url;
use created_url::created_resource_url_if_complete;
use exact_push::plan_exact_push;
use exact_push::plan_exact_push_observing;
#[cfg(test)]
#[cfg(test)]
use failed_create::reconcile_failed_github_create;
use failed_create::reconcile_failed_github_create_with_deadline;
use failed_push::reconcile_failed_push;
use failed_write::failed_remote_write_outcome;
pub(super) use failed_write::is_builtin_transport_url;
use failed_write::push_remote_uses_builtin_transports;
use gh_arguments::gh_flag_takes_value;
use gh_arguments::gh_short_flag_is_body_file;
pub(crate) use gh_command::github_command;
pub(super) use gh_command::remove_inherited_git_config_overrides;
#[cfg(test)]
use gh_files::gh_file_arguments;
use gh_files::validate_gh_file_arguments;
use gh_labels::LABEL_VOCABULARY_PREVIEW;
use gh_labels::gh_flag_values;
use gh_labels::gh_requested_labels;
use gh_labels::github_label_vocabulary;
use gh_labels::should_invalidate_open_pr_listing;
pub(super) use gh_topology::gh_pr_edit_changes_base;
use gh_topology::gh_pr_topology_write;
use gh_topology::gh_subcommand;
use label_refusal::refuse_undefined_labels;
use own_branch::own_rescue_ref;
use own_branch::own_session_branch_scope;
use own_branch::request_may_touch_rescue_ref;
use own_branch::request_names_branch;
pub(crate) use owner_gone::operation_owner_proven_gone;
use owner_gone::recorded_provider_gone;
pub(crate) use owner_gone::running_operation_orphaned;
use parse_trace::parse_git_transfer_trace;
pub(crate) use paths::is_within;
use paths::push_stage_span;
use planning_fields::add_failure_stderr_if_complete;
use planning_fields::add_operation_liveness;
use planning_fields::with_push_planning;
pub(crate) use planning_fields::worktree_relative_push_sources;
use post_merge::deferred_post_merge_cleanup;
use post_merge::tracking_upstream_parts;
use push_refusal::classify_github_refusal_if_complete;
use push_refusal::push_provably_sent_no_update;
use push_sources::pin_push_sources;
use push_sources::push_sets_upstream;
use redaction_command::redacted_command;
use redaction_github::hidden_value;
use redaction_github::redacted_setting;
use redaction_github::short_text_flag;
pub(super) use redaction_parts::is_github_pull_request_merge;
use redaction_parts::redact_config_assignment;
use redaction_parts::redact_header;
use refusal::classify_github_refusal;
use refusal::github_http_statuses;
use remote_contact::inspect_git_transfer_trace;
use session_push::UNKNOWN_PUSH_SETTLE_AGE_MS;
use session_push::settle_unknown_session_push;
use session_push::try_reconcile_session_push;
use session_push_inner::try_reconcile_session_push_inner;
use timed_out_push::PRE_LANE_REMOTE_READ_BUDGET;
use timed_out_push::UNKNOWN_PUSH_REMOTE_READ_BUDGET;
use timed_out_push::observe_timed_out_push;
use timed_out_push::settle_timed_out_push;
use tools::GH_INHERITED_ENV;
use tools::TRUSTED_TOOL_DIRS;
use tools::gh_program;
#[cfg(test)]
use tools::gh_search_dirs;
#[cfg(test)]
use tools::trusted_tool;
use transfer_trace::GitTransferTrace;
use transfer_trace::MICROS_PER_DAY;
use transfer_trace::RemoteContactEvidence;
use transfer_trace::push_process_split;
use transfer_trace::push_timeout_timing;
use transfer_trace::trace2_time_of_day_us;
use transfer_trace::trace2_us;
use unsent::GITHUB_REQUEST_NOT_SENT;
use unsent::PUSH_FAILED_BEFORE_REMOTE_REFS;
#[cfg(test)]
use unsent::classify_github_unsent_request;
use unsent::classify_github_unsent_request_if_complete;
use unsent::push_failed_before_remote_refs;

/// A pushed destination ref, and a check of the tip a push's under-lock
/// remote read saw there (`None`: the ref does not exist on the remote).
pub(crate) type RemoteTipCheck<'a> = (&'a str, &'a dyn Fn(Option<&str>) -> Result<(), String>);

/// Native JJ only replaces the child process. The Git-shaped request still
/// declares the exact ref footprint for locking, policy and reconciliation.
enum JjTransport<'a> {
    BookmarkPush {
        operation: &'a str,
        bookmark: &'a str,
        head: &'a str,
        gated_base: &'a str,
    },
}
