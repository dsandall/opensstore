//! Where opensstore sits inside a workspace: `modules/opensstore` (shortshift's layout and
//! the image's `/repo`), else `toolchains/opensstore` (older checkouts). Both are two levels
//! below the workspace root, so relative paths between them and the projects are unchanged.

use std::path::{Path, PathBuf};

pub const CANDIDATES: [&str; 2] = ["modules/opensstore", "toolchains/opensstore"];

/// The workspace-relative opensstore dir present under `root` (first candidate when none is).
pub fn rel(root: &Path) -> &'static str {
    CANDIDATES
        .iter()
        .find(|c| root.join(c).join("split_flow").is_dir())
        .copied()
        .unwrap_or(CANDIDATES[0])
}

/// `root` holds an opensstore split_flow tree under one of the candidate dirs.
pub fn is_workspace(root: &Path) -> bool {
    CANDIDATES
        .iter()
        .any(|c| root.join(c).join("split_flow").is_dir())
}

pub fn opensstore_dir(root: &Path) -> PathBuf {
    root.join(rel(root))
}

pub fn split_dir(root: &Path) -> PathBuf {
    opensstore_dir(root).join("split_flow")
}

#[cfg(test)]
#[path = "tests/layout_tests.rs"]
mod tests;
