//! Where the folder's files come from: origin/main through git, or the
//! working tree.

use crate::ProjectError;
use std::collections::BTreeSet;
use std::process::{Command, Output, Stdio};

const REF: &str = "origin/main";

pub(crate) enum Source {
    Git(BTreeSet<String>),
    Disk,
}

impl Source {
    pub(crate) fn open(working_tree: bool) -> Result<Self, ProjectError> {
        if working_tree {
            return Ok(Self::Disk);
        }
        let found = git(&["rev-parse", "--verify", "--quiet", "origin/main^{commit}"])?;
        match found.status.code() {
            Some(0) => {}
            Some(1) => return Err(ProjectError::MissingRef),
            _ => return Err(failed("rev-parse", &found)),
        }
        let listed = git(&["ls-tree", "--full-tree", "--name-only", REF, "ostinato/"])?;
        if !listed.status.success() {
            return Err(failed("ls-tree", &listed));
        }
        let names = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .map(str::to_owned)
            .collect();
        Ok(Self::Git(names))
    }

    /// The file's bytes, or `None` when it is not there.
    pub(crate) fn read(&self, name: &str) -> Result<Option<Vec<u8>>, ProjectError> {
        let path = format!("ostinato/{name}");
        match self {
            Self::Git(names) => {
                if !names.contains(&path) {
                    return Ok(None);
                }
                let shown = git(&["show", &format!("{REF}:{path}")])?;
                if shown.status.success() {
                    Ok(Some(shown.stdout))
                } else {
                    Err(failed("show", &shown))
                }
            }
            Self::Disk => match std::fs::read(&path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(source) => Err(ProjectError::Read { path, source }),
            },
        }
    }
}

fn git(args: &[&str]) -> Result<Output, ProjectError> {
    Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(ProjectError::Spawn)
}

fn failed(what: &str, output: &Output) -> ProjectError {
    ProjectError::Git {
        command: what.to_owned(),
        message: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}
