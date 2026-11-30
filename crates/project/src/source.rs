//! Where the folder's files come from: origin/main through git, or the
//! working tree.

use crate::ProjectError;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const REF: &str = "refs/remotes/origin/main";

pub(crate) enum Source {
    Git {
        commit: String,
        names: BTreeSet<String>,
    },
    Disk(PathBuf),
}

impl Source {
    pub(crate) fn open(working_tree: bool) -> Result<Self, ProjectError> {
        if working_tree {
            let top = git(&["rev-parse", "--show-toplevel"])?;
            if !top.status.success() {
                return Err(failed("rev-parse", &top));
            }
            let root = String::from_utf8_lossy(&top.stdout).trim_end().to_owned();
            return Ok(Self::Disk(PathBuf::from(root)));
        }
        let wanted = format!("{REF}^{{commit}}");
        let found = git(&["rev-parse", "--verify", "--quiet", &wanted])?;
        match found.status.code() {
            Some(0) => {}
            Some(1) => return Err(ProjectError::MissingRef),
            _ => return Err(failed("rev-parse", &found)),
        }
        let commit = String::from_utf8_lossy(&found.stdout).trim().to_owned();
        let listed = git(&[
            "ls-tree",
            "--full-tree",
            "--name-only",
            &commit,
            "ostinato/",
        ])?;
        if !listed.status.success() {
            return Err(failed("ls-tree", &listed));
        }
        let names = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        Ok(Self::Git { commit, names })
    }

    /// The commit read, abbreviated, or `None` for the working tree.
    pub(crate) fn short_commit(&self) -> Result<Option<String>, ProjectError> {
        let Self::Git { commit, .. } = self else {
            return Ok(None);
        };
        let short = git(&["rev-parse", "--short", commit])?;
        if !short.status.success() {
            return Err(failed("rev-parse", &short));
        }
        Ok(Some(
            String::from_utf8_lossy(&short.stdout).trim().to_owned(),
        ))
    }

    /// The file's bytes, or `None` when it is not there.
    pub(crate) fn read(&self, name: &str) -> Result<Option<Vec<u8>>, ProjectError> {
        let path = format!("ostinato/{name}");
        match self {
            Self::Git { commit, names } => {
                if !names.contains(&path) {
                    return Ok(None);
                }
                let shown = git(&["show", &format!("{commit}:{path}")])?;
                if shown.status.success() {
                    Ok(Some(shown.stdout))
                } else {
                    Err(failed("show", &shown))
                }
            }
            Self::Disk(root) => match std::fs::read(root.join(&path)) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(source) => Err(ProjectError::Read { path, source }),
            },
        }
    }
}

fn git(args: &[&str]) -> Result<Output, ProjectError> {
    let mut command = Command::new("git");
    command.args(args).stdin(Stdio::null());
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command.output().map_err(ProjectError::Spawn)
}

fn failed(what: &str, output: &Output) -> ProjectError {
    ProjectError::Git {
        command: what.to_owned(),
        message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}
