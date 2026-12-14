use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    backend::Target,
    hq::{Client, decode},
    review_diff::escaped_path,
};

#[derive(Deserialize)]
pub struct Worktree {
    pub directory: Option<String>,
    pub repository: Option<Repository>,
}

#[derive(Deserialize)]
pub struct Repository {
    pub root: String,
    pub linked: bool,
    pub branch: Option<String>,
    pub detached: bool,
    pub revision: Option<String>,
    pub upstream: Option<String>,
    pub ahead: Option<usize>,
    pub behind: Option<usize>,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub conflicts: usize,
    pub total: usize,
    pub files: Vec<Change>,
    pub file_matches: Option<usize>,
    pub branches: Option<Branches>,
    pub branch_error: Option<String>,
    pub checkouts: Option<Checkouts>,
    pub checkout_error: Option<String>,
    pub lines: Option<LineTotals>,
    pub line_error: Option<String>,
    pub close_assessment: Option<CloseAssessment>,
    pub close_error: Option<String>,
}

#[derive(Deserialize)]
pub struct CloseAssessment {
    pub base: Option<String>,
    pub merged: Option<bool>,
    pub locked: Option<bool>,
}

#[derive(Deserialize)]
pub struct LineTotals {
    pub staged: LineCount,
    pub unstaged: LineCount,
}

#[derive(Deserialize)]
pub struct LineCount {
    pub added: u64,
    pub removed: u64,
    pub binary: usize,
}

#[derive(Deserialize)]
pub struct Checkouts {
    pub options: Vec<Checkout>,
    pub limited: bool,
}

#[derive(Deserialize)]
pub struct Checkout {
    pub path: String,
    pub branch: Option<String>,
    pub revision: Option<String>,
    pub locked: bool,
    pub bare: bool,
    pub available: bool,
}

#[derive(Deserialize)]
pub struct Branches {
    pub options: Vec<Branch>,
    pub limited: bool,
    pub current: Option<String>,
    pub default: Option<String>,
}

#[derive(Serialize)]
pub struct BranchReview {
    #[serde(flatten)]
    pub terminal: Target,
    pub root: String,
    pub base: String,
    pub topic: String,
}

#[derive(Deserialize)]
pub struct Branch {
    pub reference: String,
    pub suggested: bool,
}

pub fn branch_name(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
        .unwrap_or(reference)
}

pub fn branch_kind(reference: &str) -> Option<&'static str> {
    if reference.starts_with("refs/heads/") {
        Some("local")
    } else if reference.starts_with("refs/remotes/") {
        Some("remote")
    } else {
        None
    }
}

pub fn qualified_branch_name(reference: &str) -> String {
    let name = escaped_path(branch_name(reference));
    branch_kind(reference).map_or_else(|| name.to_string(), |kind| format!("{name} ({kind})"))
}

#[derive(Deserialize)]
pub struct Change {
    pub path: String,
    pub original: Option<String>,
    pub index: char,
    pub worktree: char,
    pub kind: Kind,
    #[serde(default)]
    pub missing_stages: Vec<ConflictSide>,
    pub staged_lines: Option<LineCount>,
    pub unstaged_lines: Option<LineCount>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Tracked,
    Untracked,
    Conflict,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DiffScope {
    Staged,
    Unstaged,
    Branch(String),
    BranchPair {
        base: String,
        topic: String,
    },
    CommittedFile {
        path: String,
        base: String,
        head: String,
    },
    Tracked {
        path: String,
        original: Option<String>,
        staged: bool,
    },
    Untracked(String),
    ReportFiles {
        paths: Vec<String>,
        patch: ReportPatch,
    },
    Conflict {
        path: String,
        side: ConflictSide,
        missing_stages: Vec<ConflictSide>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ReportPatch {
    Staged,
    Unstaged,
    Untracked,
    Committed { base: String, head: String },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ConflictSide {
    Base,
    Ours,
    Theirs,
}

impl ConflictSide {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Base => "Base",
            Self::Ours => "Ours",
            Self::Theirs => "Theirs",
        }
    }

    pub const fn query(self) -> &'static str {
        match self {
            Self::Base => "base",
            Self::Ours => "ours",
            Self::Theirs => "theirs",
        }
    }

    pub const fn absent(self) -> &'static str {
        match self {
            Self::Base => "Base has no file",
            Self::Ours => "Ours has no file",
            Self::Theirs => "Theirs has no file",
        }
    }
}

impl DiffScope {
    pub const fn is_branch_comparison(&self) -> bool {
        matches!(self, Self::Branch(_) | Self::BranchPair { .. })
    }

    pub const fn is_untracked(&self) -> bool {
        matches!(
            self,
            Self::Untracked(_)
                | Self::ReportFiles {
                    patch: ReportPatch::Untracked,
                    ..
                }
        )
    }

    pub fn comparison_title(&self) -> Option<String> {
        match self {
            Self::Branch(base) => Some(format!("HEAD from {}", escaped_path(branch_name(base)))),
            Self::BranchPair { base, topic } if branch_name(base) == branch_name(topic) => {
                Some(format!(
                    "{} from {}",
                    qualified_branch_name(topic),
                    qualified_branch_name(base),
                ))
            }
            Self::BranchPair { base, topic } => Some(format!(
                "{} from {}",
                escaped_path(branch_name(topic)),
                escaped_path(branch_name(base)),
            )),
            _ => None,
        }
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::Staged => "Staged",
            Self::Unstaged => "Unstaged",
            Self::Tracked { staged: true, .. } => "Staged file",
            Self::Tracked { staged: false, .. } => "Unstaged file",
            Self::Branch(_) | Self::BranchPair { .. } => "Committed",
            Self::CommittedFile { .. } => "Pinned commits",
            Self::ReportFiles { patch, .. } => match patch {
                ReportPatch::Staged => "Staged",
                ReportPatch::Unstaged => "Unstaged",
                ReportPatch::Untracked => "Untracked",
                ReportPatch::Committed { .. } => "Pinned commits",
            },
            Self::Untracked(_) => "Untracked",
            Self::Conflict { .. } => "Conflict",
        }
    }

    pub(crate) const fn query(&self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Tracked { staged: true, .. } => "staged-file",
            Self::Tracked { staged: false, .. } => "unstaged-file",
            Self::Branch(_) => "branch",
            Self::BranchPair { .. } => "branch-pair",
            Self::CommittedFile { .. } => "committed-file",
            Self::ReportFiles { patch, .. } => match patch {
                ReportPatch::Staged => "staged-files",
                ReportPatch::Unstaged => "unstaged-files",
                ReportPatch::Untracked => "untracked-files",
                ReportPatch::Committed { .. } => "committed-files",
            },
            Self::Untracked(_) => "untracked",
            Self::Conflict { .. } => "conflict",
        }
    }
}

struct Request {
    serial: u64,
    target: Target,
    listing: Listing,
    find: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Listing {
    pub branches: bool,
    pub checkouts: bool,
    pub lines: bool,
    pub assess_close: bool,
}

pub struct Update {
    pub serial: u64,
    pub value: Result<Box<Worktree>, String>,
    pub listing: Listing,
    pub find: Option<String>,
}

pub struct Worker {
    requests: mpsc::Sender<Request>,
    updates: mpsc::Receiver<Update>,
}

impl Worker {
    pub(crate) fn start(client: Client, wake: impl Fn() + Send + 'static) -> Result<Self> {
        let (requests, receive) = mpsc::channel::<Request>();
        let (send, updates) = mpsc::channel();
        std::thread::Builder::new()
            .name("git-worktree-reader".into())
            .spawn(move || {
                while let Ok(mut read) = receive.recv() {
                    for latest in receive.try_iter() {
                        read = latest;
                    }
                    let response = client.local_target(&read.target).and_then(|target| {
                        let request = client
                            .agent
                            .get(format!("{}/v1/worktree", client.origin))
                            .header("Authorization", &client.authorization)
                            .query("session", &target.session)
                            .query("block", &target.block)
                            .query("branches", if read.listing.branches { "1" } else { "0" })
                            .query("checkouts", if read.listing.checkouts { "1" } else { "0" })
                            .query("lines", if read.listing.lines { "1" } else { "0" })
                            .query(
                                "assess_close",
                                if read.listing.assess_close { "1" } else { "0" },
                            );
                        let request = if let Some(find) = &read.find {
                            request.query("find", find)
                        } else {
                            request
                        };
                        request
                            .config()
                            .http_status_as_error(false)
                            .timeout_global(Some(Duration::from_secs(
                                9 + u64::from(read.listing.branches) * 4
                                    + u64::from(read.listing.checkouts) * 4
                                    + u64::from(read.listing.lines) * 7
                                    + u64::from(read.listing.assess_close) * 12,
                            )))
                            .build()
                            .call()
                            .context("Could not inspect Git on the Rex host")
                            .and_then(|response| decode(response, 4 * 1024 * 1024))
                    });
                    if send
                        .send(Update {
                            serial: read.serial,
                            listing: read.listing,
                            find: read.find,
                            value: response.map(Box::new).map_err(|e| e.to_string()),
                        })
                        .is_err()
                    {
                        break;
                    }
                    wake();
                }
            })?;
        Ok(Self { requests, updates })
    }

    pub fn read(
        &self,
        serial: u64,
        target: Target,
        listing: Listing,
        find: Option<String>,
    ) -> Result<()> {
        self.requests
            .send(Request {
                serial,
                target,
                listing,
                find,
            })
            .context("Git reader stopped")
    }

    pub fn drain(&self) -> impl Iterator<Item = Update> + '_ {
        self.updates.try_iter()
    }
}
