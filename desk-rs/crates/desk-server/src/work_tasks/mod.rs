//! Задачи рабочих проектов: agtx + PR + issues + баги + заметки — порт `work-tasks.ts`.

mod api;
mod build;
mod link;
mod native;
mod readiness;
mod sources;
mod stage;

pub use api::*;
pub use build::*;
pub use link::*;
pub use native::*;
pub use readiness::*;
pub use sources::*;
pub use stage::*;

use std::sync::Arc;

use anyhow::anyhow;

use crate::bugs::{bug_stage, bug_status_label, read_bugs};
use crate::config::WorkProject;
use crate::desk::Desk;
use crate::git::{branch_state, list_repos, RepoRef, Snapshots};
use crate::readiness::{describe_branch, percent, Steps};
use crate::tasks::{commits_and_dirty, repo_info, stage_rank};
use crate::types::{
    AgtxTask, BoardMark, BranchState, BugEntry, GithubIssue, GithubPr, Readiness, RepoInfo, Stage, StepState, TaskNoteDetail, WorkSource, WorkTask,
    WorkTaskDetail,
};
use crate::util::{now_millis, parse_date_ms};

#[cfg(test)]
mod tests;
