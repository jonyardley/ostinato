//! Reading the builder's hand-over note, and clearing a stale one before a
//! session starts. The session writes the note, so osti reads it as it
//! reads the outbox (docs/record-format.md): never through a link, only a
//! plain file with one link, and only up to a size.

use std::fs::{Metadata, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The folder, in the worktree, that holds the note.
const FOLDER: &str = ".ostinato";
/// The note's name in that folder.
const NAME: &str = "handover.md";

/// The most a hand-over note may hold, in bytes, as for the outbox.
pub const HANDOVER_LIMIT: u64 = 64 * 1024;

/// `O_NOFOLLOW | O_NONBLOCK`, as crates/record/src/outbox.rs writes them
/// out, since the workspace has no libc.
#[cfg(target_os = "macos")]
const OPEN_FLAGS: i32 = 0x100 | 0x4;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "x86", target_arch = "riscv64")
))]
const OPEN_FLAGS: i32 = 0o400_000 | 0o4000;
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const OPEN_FLAGS: i32 = 0o100_000 | 0o4000;

/// Why the note cannot be read, or a stale one cleared.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HandoverError {
    /// There is no note.
    #[error("there is no hand-over note at {0}")]
    Missing(PathBuf),
    /// `.ostinato` is a symbolic link or not a folder.
    #[error("{0} is a symbolic link or not a folder")]
    NotFolder(PathBuf),
    /// The note is a symbolic link, not a plain file, or has another hard
    /// link.
    #[error("{0} is a symbolic link, not a plain file, or has another hard link")]
    NotPlain(PathBuf),
    /// The note holds more than [`HANDOVER_LIMIT`] bytes.
    #[error("{0} holds more than the {HANDOVER_LIMIT} bytes a hand-over note may hold")]
    TooBig(PathBuf),
    /// The note, or `.ostinato`, changed between the look and the open.
    #[error("{0} changed while it was being read")]
    Changed(PathBuf),
    /// The note is not UTF-8 text.
    #[error("{0} is not UTF-8 text")]
    NotUtf8(PathBuf),
    /// The file system refused.
    #[error("could not read or remove {path}: {source}")]
    Io {
        /// The file or folder.
        path: PathBuf,
        /// What the file system said.
        #[source]
        source: std::io::Error,
    },
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> HandoverError + '_ {
    move |source| HandoverError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The `.ostinato` folder's path and what it was when looked at, `None`
/// when it is not there.
fn folder(worktree: &Path) -> Result<Option<(PathBuf, Metadata)>, HandoverError> {
    let path = worktree.join(FOLDER);
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(io(&path)(err)),
        Ok(meta) if meta.is_dir() => Ok(Some((path, meta))),
        Ok(_) => Err(HandoverError::NotFolder(path)),
    }
}

/// Refuses when `.ostinato` is no longer the folder `looked` saw, as
/// crates/record/src/outbox.rs checks its folder after taking the outbox.
fn same_folder(path: &Path, looked: &Metadata) -> Result<(), HandoverError> {
    let now = std::fs::symlink_metadata(path).map_err(io(path))?;
    if !now.is_dir() || (now.dev(), now.ino()) != (looked.dev(), looked.ino()) {
        return Err(HandoverError::Changed(path.to_path_buf()));
    }
    Ok(())
}

fn plain(meta: &Metadata, path: &Path) -> Result<(), HandoverError> {
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(HandoverError::NotPlain(path.to_path_buf()));
    }
    if meta.len() > HANDOVER_LIMIT {
        return Err(HandoverError::TooBig(path.to_path_buf()));
    }
    Ok(())
}

/// The hand-over note in `worktree`, as text. The caller must have ended
/// the session's processes first: the checks narrow a race with one still
/// running, they do not close it.
///
/// # Errors
///
/// A [`HandoverError`] when there is no note, when it or `.ostinato` is a
/// symbolic link, when it is not a plain file with one link, when it is
/// over [`HANDOVER_LIMIT`] or not UTF-8, or when it cannot be read.
pub fn read_handover(worktree: &Path) -> Result<String, HandoverError> {
    read_named(worktree, NAME)
}

/// The retro's file `name` in `worktree`'s `.ostinato` folder, read with
/// the hand-over note's checks.
///
/// # Errors
///
/// As [`read_handover`].
pub fn read_retro(worktree: &Path, name: &str) -> Result<String, HandoverError> {
    read_named(worktree, name)
}

fn read_named(worktree: &Path, name: &str) -> Result<String, HandoverError> {
    let missing = || HandoverError::Missing(worktree.join(FOLDER).join(name));
    let (folder, folder_meta) = folder(worktree)?.ok_or_else(missing)?;
    let path = folder.join(name);
    let looked = match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Err(missing()),
        Err(err) => return Err(io(&path)(err)),
        Ok(meta) => meta,
    };
    plain(&looked, &path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_FLAGS)
        .open(&path)
        .map_err(io(&path))?;
    same_folder(&folder, &folder_meta)?;
    let meta = file.metadata().map_err(io(&path))?;
    plain(&meta, &path)?;
    if (meta.dev(), meta.ino()) != (looked.dev(), looked.ino()) {
        return Err(HandoverError::Changed(path));
    }
    let mut bytes = Vec::new();
    file.take(HANDOVER_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(io(&path))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > HANDOVER_LIMIT) {
        return Err(HandoverError::TooBig(path));
    }
    String::from_utf8(bytes).map_err(|_| HandoverError::NotUtf8(path))
}

/// Removes a hand-over note left in `worktree` by an earlier attempt, so
/// the next session's note is its own. A note that is a symbolic link is
/// removed as a link; its target is not touched. The caller must have
/// ended the earlier session's processes first: the checks narrow a race
/// with one still running, they do not close it.
///
/// # Errors
///
/// A [`HandoverError`] when `.ostinato` is a symbolic link or not a folder,
/// when the note is a folder, or when it cannot be removed.
pub fn clear_handover(worktree: &Path) -> Result<(), HandoverError> {
    clear_named(worktree, NAME)
}

/// Removes the retro's file `name` as [`clear_handover`] removes a note.
///
/// # Errors
///
/// As [`clear_handover`].
pub fn clear_retro(worktree: &Path, name: &str) -> Result<(), HandoverError> {
    clear_named(worktree, name)
}

fn clear_named(worktree: &Path, name: &str) -> Result<(), HandoverError> {
    let Some((folder, folder_meta)) = folder(worktree)? else {
        return Ok(());
    };
    let path = folder.join(name);
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(io(&path)(err)),
        Ok(meta) if meta.is_dir() => return Err(HandoverError::NotPlain(path)),
        Ok(_) => {}
    }
    same_folder(&folder, &folder_meta)?;
    match std::fs::remove_file(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        other => other.map_err(io(&path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::start::HANDOVER_FILE;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn worktree(name: &str) -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "osti-loop-handover-{name}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(FOLDER)).unwrap();
        dir
    }

    #[test]
    fn the_folder_and_name_are_the_briefs_path() {
        assert_eq!(format!("{FOLDER}/{NAME}"), HANDOVER_FILE);
    }

    #[test]
    fn reads_a_plain_note() {
        let dir = worktree("plain");
        std::fs::write(dir.join(HANDOVER_FILE), "Built it.\nLessons: none.").unwrap();
        assert_eq!(read_handover(&dir).unwrap(), "Built it.\nLessons: none.");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_note_is_missing() {
        let dir = worktree("missing");
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::Missing(_))
        ));
        std::fs::remove_dir(dir.join(FOLDER)).unwrap();
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::Missing(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_linked_note_is_refused() {
        let dir = worktree("link");
        std::fs::write(dir.join("secret"), "owner's").unwrap();
        symlink(dir.join("secret"), dir.join(HANDOVER_FILE)).unwrap();
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::NotPlain(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_hard_linked_note_is_refused() {
        let dir = worktree("hard");
        std::fs::write(dir.join("secret"), "owner's").unwrap();
        std::fs::hard_link(dir.join("secret"), dir.join(HANDOVER_FILE)).unwrap();
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::NotPlain(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_linked_folder_is_refused_for_reading_and_clearing() {
        let dir = worktree("folder");
        std::fs::remove_dir(dir.join(FOLDER)).unwrap();
        std::fs::create_dir(dir.join("elsewhere")).unwrap();
        std::fs::write(dir.join("elsewhere").join(NAME), "note").unwrap();
        symlink(dir.join("elsewhere"), dir.join(FOLDER)).unwrap();
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::NotFolder(_))
        ));
        assert!(matches!(
            clear_handover(&dir),
            Err(HandoverError::NotFolder(_))
        ));
        assert!(dir.join("elsewhere").join(NAME).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_swapped_after_the_look_is_refused() {
        let dir = worktree("swapped");
        let path = dir.join(FOLDER);
        let looked = std::fs::symlink_metadata(&path).unwrap();
        same_folder(&path, &looked).unwrap();
        std::fs::rename(&path, dir.join("old")).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(matches!(
            same_folder(&path, &looked),
            Err(HandoverError::Changed(_))
        ));
        std::fs::remove_dir(&path).unwrap();
        symlink(dir.join("old"), &path).unwrap();
        assert!(matches!(
            same_folder(&path, &looked),
            Err(HandoverError::Changed(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_at_the_note_is_refused() {
        let dir = worktree("dir");
        std::fs::create_dir(dir.join(HANDOVER_FILE)).unwrap();
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::NotPlain(_))
        ));
        assert!(matches!(
            clear_handover(&dir),
            Err(HandoverError::NotPlain(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_note_over_the_limit_is_refused() {
        let dir = worktree("big");
        let limit = usize::try_from(HANDOVER_LIMIT).unwrap();
        std::fs::write(dir.join(HANDOVER_FILE), "a".repeat(limit)).unwrap();
        assert!(read_handover(&dir).is_ok());
        std::fs::write(dir.join(HANDOVER_FILE), "a".repeat(limit + 1)).unwrap();
        assert!(matches!(read_handover(&dir), Err(HandoverError::TooBig(_))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_note_that_is_not_utf8_is_refused() {
        let dir = worktree("utf8");
        std::fs::write(dir.join(HANDOVER_FILE), b"\xff").unwrap();
        assert!(matches!(
            read_handover(&dir),
            Err(HandoverError::NotUtf8(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clearing_removes_a_stale_note_and_is_fine_with_none() {
        let dir = worktree("clear");
        clear_handover(&dir).unwrap();
        std::fs::write(dir.join(HANDOVER_FILE), "last attempt").unwrap();
        clear_handover(&dir).unwrap();
        assert!(!dir.join(HANDOVER_FILE).exists());
        std::fs::remove_dir(dir.join(FOLDER)).unwrap();
        clear_handover(&dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clearing_a_linked_note_removes_the_link_not_its_target() {
        let dir = worktree("clear-link");
        std::fs::write(dir.join("target"), "kept").unwrap();
        symlink(dir.join("target"), dir.join(HANDOVER_FILE)).unwrap();
        clear_handover(&dir).unwrap();
        assert!(std::fs::symlink_metadata(dir.join(HANDOVER_FILE)).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("target")).unwrap(), "kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
