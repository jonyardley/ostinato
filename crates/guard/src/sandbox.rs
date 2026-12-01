//! The sandbox block `osti guard install` writes into a worktree's local
//! settings: Claude Code's own sandbox, which runs every Bash and Monitor
//! command under macOS Seatbelt, so an unattended session cannot read the
//! owner's GitHub login, SSH keys or Keychain (docs/guards.md, "The
//! sandbox"; issue #18).

use std::path::{Path, PathBuf};

use crate::json::{Json, entry};

/// The sandbox's switches, set to these values by every install, whatever
/// the file held. `allowUnsandboxedCommands: false` makes Claude Code
/// ignore a command's request to run outside the sandbox;
/// `enableWeakerNetworkIsolation` lets gh check GitHub's TLS certificate,
/// which it cannot do under the full network isolation on macOS.
pub const SWITCHES: [(&str, bool); 5] = [
    ("enabled", true),
    ("failIfUnavailable", true),
    ("autoAllowBashIfSandboxed", true),
    ("allowUnsandboxedCommands", false),
    ("enableWeakerNetworkIsolation", true),
];

/// The network switch, set to true by every install. Claude Code reads it
/// only from user settings, managed settings or `--settings`, so in the
/// local settings it does nothing until a loop passes the same value at
/// launch; it is written so the block says what the loop must enforce.
pub const STRICT_ALLOWLIST: &str = "strictAllowlist";

/// The owner's credentials a sandboxed command may not read, and whether
/// each is a folder. Each also gets `Read` deny rules, since the built-in
/// file tools run outside the sandbox. `~/.claude` as a whole cannot be
/// denied: the session's env file lives under it.
pub const CREDENTIALS: [(&str, bool); 16] = [
    ("~/.config/gh", true),
    ("~/.ssh", true),
    ("~/Library/Keychains", true),
    ("~/.aws", true),
    ("~/.gnupg", true),
    ("~/.docker", true),
    ("~/.kube", true),
    ("~/.config/gcloud", true),
    ("~/.netrc", false),
    ("~/.git-credentials", false),
    ("~/.config/git/credentials", false),
    ("~/.cargo/credentials.toml", false),
    ("~/.cargo/credentials", false),
    ("~/.claude.json", false),
    ("~/.claude/settings.json", false),
    (AGENT_WORKDIR, true),
];

/// The folder osti makes its private folders in while it acts as the
/// agent outside every session. It is one of [`CREDENTIALS`], so the
/// token osti hands git there while it pushes is out of every session's
/// reach, a process a session left running included.
pub const AGENT_WORKDIR: &str = "~/.local/state/ostinato-agent";

/// [`AGENT_WORKDIR`] under `home`, made readable by its owner alone if it
/// is not there, and checked to be a folder and not a link.
///
/// # Errors
///
/// Why the folder could not be made or is not a plain folder.
pub fn agent_workdir(home: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::DirBuilderExt;
    let folder = home.join(AGENT_WORKDIR.trim_start_matches("~/"));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|err| format!("could not make {}: {err}", folder.display()))?;
    match std::fs::symlink_metadata(&folder) {
        Ok(meta) if meta.is_dir() => Ok(folder),
        Ok(_) => Err(format!("{} is a link or not a folder", folder.display())),
        Err(err) => Err(format!("could not check {}: {err}", folder.display())),
    }
}

/// Folders outside the worktree that `cargo deny` writes to as it fetches
/// its advisories, and cargo's registry and git folders, out of which
/// [`CARGO_LOCKED`] carves every folder cargo writes while it fetches.
pub const ALLOW_WRITE: [&str; 3] = ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"];

/// The folders inside [`ALLOW_WRITE`] that hold what cargo builds from:
/// the registry's index, its downloaded `.crate` files and the sources
/// unpacked from them, and each git dependency's database and checkouts.
/// A sandboxed command that changed a crate's `build.rs` in the sources
/// would have the owner's next build of that crate, outside the sandbox,
/// run it; one that planted a `.crate` in the cache for a version the
/// owner adds later would have cargo unpack it unchecked; one that planted
/// a config or hook in a git database would have it run on the owner's
/// next fetch with the git program. Claude Code lets a `denyWrite` entry
/// carve a folder out of an `allowWrite` one. So a session builds only
/// what is already unpacked: adding or updating a dependency, `cargo
/// update` and any index refresh need `cargo fetch` outside the session
/// first (docs/guards.md).
pub const CARGO_LOCKED: [&str; 5] = [
    "~/.cargo/registry/index",
    "~/.cargo/registry/cache",
    "~/.cargo/registry/src",
    "~/.cargo/git/db",
    "~/.cargo/git/checkouts",
];

/// The hosts a sandboxed command may reach: github.com, for `cargo deny`'s
/// advisory database and git dependencies, which cargo clones from there,
/// and the crates hosts, for cargo. Not GitHub's API ([`reaches_github_api`]):
/// osti does everything a session once used gh for, as the agent (#101).
/// Not rustup's: a sandboxed command may not write `~/.rustup`, whose
/// toolchains run outside the sandbox too, so the pinned toolchain is
/// installed beforehand.
pub const ALLOWED_DOMAINS: [&str; 4] = [
    "github.com",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
];

/// Hosts that serve GitHub's API, with a name under each, against which
/// [`reaches_github_api`] tests a host list entry.
const GITHUB_API: [&str; 4] = [
    "api.github.com",
    "uploads.github.com",
    "x.api.github.com",
    "x.uploads.github.com",
];

/// Whether the host list entry `host` would let a sandboxed command reach
/// GitHub's API: compared without case or trailing dots, with each `*`
/// matching any run of characters, dots included. The install takes each
/// such entry out of the host list, so an older install's entry, or a
/// project's, does not carry into a session.
#[must_use]
pub fn reaches_github_api(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    GITHUB_API
        .iter()
        .any(|api| glob_matches(host.as_bytes(), api.as_bytes()))
}

/// Whether `pattern`, in which `*` matches any run of bytes, matches all
/// of `text`.
fn glob_matches(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut back: Option<(usize, usize)> = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                back = Some((p, t));
                p += 1;
            }
            Some(&b) if text.get(t) == Some(&b) => {
                p += 1;
                t += 1;
            }
            _ => match back {
                Some((star, from)) => {
                    p = star + 1;
                    t = from + 1;
                    back = Some((star, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern
        .get(p..)
        .is_some_and(|rest| rest.iter().all(|b| *b == b'*'))
}

/// The built-in tools that fetch from the web. They run outside the
/// sandbox and ignore its host list, so each gets a deny rule
/// (docs/guards.md, "What it does not block").
pub const WEB_TOOLS: [&str; 2] = ["WebFetch", "WebSearch"];

/// The folder of every session's env file, which is run before each shell
/// command and keeps every GitHub token out of it, so the file tools may
/// not change it (docs/guards.md, "The agent's identity").
pub const SESSION_ENV: &str = "~/.claude/session-env";

/// The files in a linked worktree's admin folder (`<common git
/// dir>/worktrees/<name>`) that say where the repository is and what config
/// git reads there. A sandboxed command that rewrote one could point git
/// at a config holding `core.fsmonitor`, which the owner's next git
/// command in the worktree runs outside the sandbox. The rest of the
/// admin folder (HEAD, the index, logs) stays writable, or commits fail.
/// They are denied in the worktree's own admin folder and, through a
/// pattern, in every admin folder under the repository's git folder, since
/// git reads another worktree's from that worktree; each admin folder there
/// at install time also gets them by its own name, so it cannot be renamed
/// aside, changed and renamed back.
pub const ADMIN_FILES: [&str; 3] = ["commondir", "gitdir", "config.worktree"];

/// The files and folder in a repository's own git folder (a plain
/// checkout's `.git`, or a linked worktree's common git dir) whose change
/// runs code or moves where git reads config: the config, the per worktree
/// config, the hooks, and `commondir`, which git reads in any git folder
/// and follows to the config it then reads. Claude Code's sandbox already
/// denies writes to `config` and `hooks` there; they are written so the
/// block holds on its own. HEAD, the index, refs, objects and logs stay
/// writable, or commits fail. They are denied in every submodule's git
/// folder under it too, through a pattern and by path for each there at
/// install time, since the owner's git status in the repository looks into
/// each submodule and reads its config.
pub const GIT_DIR_FILES: [&str; 4] = ["config", "config.worktree", "hooks", "commondir"];

/// The folder in a repository's own git folder that holds each linked
/// worktree's admin folder.
const WORKTREES: &str = "worktrees";

/// The folder in a repository's own git folder, and in an admin folder,
/// that holds each submodule's git folder, at the submodule's name, which
/// may hold a `/`. A submodule's own git folder holds its submodules' the
/// same way.
const MODULES: &str = "modules";

/// How many folders deep below a `modules` folder the install looks for
/// submodule git folders before it fails; git makes nothing near as deep.
const MAX_DEPTH: usize = 32;

/// What a repository's own git folder held at install time, as far as the
/// install names it: paths relative to that git folder, each holding no
/// character a rule would read as a pattern.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Existing {
    /// The name of each admin folder under `worktrees`, in order; in a
    /// linked worktree, never its own.
    pub admin_folders: Vec<String>,
    /// The path of each submodule git folder at any depth under `modules`
    /// and under each of [`Existing::admin_folders`]' `modules`, such as
    /// `modules/a/modules/b` or `worktrees/wt/modules/vendor/lib`, in
    /// order.
    pub modules: Vec<String>,
}

/// What kind of git checkout the worktree is, as far as the install's
/// protection goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkout {
    /// No `.git` at all. It gets the same entries as a plain checkout with
    /// no linked worktrees, so a repository made there inside the session
    /// would start with its config and hooks protected; in practice the
    /// sandbox refuses `git init` there (docs/guards.md).
    NoRepository,
    /// A `.git` folder: a plain checkout, with what `.git` held.
    Plain(Existing),
    /// A `.git` file naming a git folder elsewhere: the admin folder of a
    /// linked worktree, and the common git dir that admin folder's
    /// `commondir` names, both by their real, absolute paths. A git folder
    /// with no `commondir` (a submodule's, or one made by `git init` or
    /// `git clone` with `--separate-git-dir`) is its own common git dir, as
    /// git reads it.
    Linked {
        /// `<common git dir>/worktrees/<name>`, or the git folder itself.
        admin: PathBuf,
        /// The repository's shared git folder.
        common: PathBuf,
        /// What the common git dir held.
        existing: Existing,
        /// The path, relative to `admin`, of each submodule git folder
        /// under the admin folder's own `modules`, in order; none when the
        /// admin folder is the common git dir, whose `existing` holds them.
        own_modules: Vec<String>,
    },
}

/// Why the worktree's git files could not be protected: the file or folder
/// at fault, and what is wrong with it, which reads on from the path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutError {
    /// The file or folder at fault.
    pub path: PathBuf,
    /// What is wrong with it, ending with what that leaves undone.
    pub why: String,
}

impl std::fmt::Display for CheckoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.path.display(), self.why)
    }
}

/// How every [`CheckoutError`] ends.
const UNPROTECTED: &str = "so the worktree's git files could not be protected";

/// A [`CheckoutError`] for `path`, with `why` before [`UNPROTECTED`].
fn unprotected(path: &Path, why: &str) -> CheckoutError {
    CheckoutError {
        path: path.to_path_buf(),
        why: format!("{why}, {UNPROTECTED}"),
    }
}

/// Characters a permission rule or a sandbox path would read as a pattern,
/// an escape or the rule's end, so a path holding one cannot be written
/// literally.
const PATTERN_CHARS: [char; 9] = ['*', '?', '[', ']', '{', '}', '(', ')', '\\'];

/// Works out what kind of checkout `worktree` is. A linked worktree's
/// admin folder is read from its `.git` file (`gitdir: <path>`, relative to
/// the worktree when not absolute) and its common git dir from the admin
/// folder's `commondir` (relative to the admin folder when not absolute),
/// each resolved to its real path, since the sandbox matches real paths.
/// When the admin folder has no `commondir`, it is the common git dir, as
/// long as it holds a `HEAD` file, as every git folder does. What the
/// repository's git folder holds is then looked through ([`existing`]).
///
/// # Errors
///
/// A [`CheckoutError`] naming the file or folder at fault when `.git` is a
/// symbolic link or something other than a file or a folder, when it
/// cannot be looked at, when it is a file that does not name a folder,
/// when `commondir` cannot be looked at or does not name a folder, when
/// the folder `.git` names has no `commondir` and no `HEAD` file, when
/// either folder's path holds a character a rule would read as a pattern,
/// or when [`existing`] fails: a silent skip would leave the files open.
pub fn checkout(worktree: &Path) -> Result<Checkout, CheckoutError> {
    let dot_git = worktree.join(".git");
    let meta = match std::fs::symlink_metadata(&dot_git) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Checkout::NoRepository);
        }
        Err(err) => {
            return Err(unprotected(
                &dot_git,
                &format!("could not be looked at ({err})"),
            ));
        }
    };
    if meta.is_dir() {
        return Ok(Checkout::Plain(existing(&dot_git, None)?));
    }
    if !meta.is_file() {
        return Err(unprotected(
            &dot_git,
            "is a symbolic link or not a plain file or folder",
        ));
    }
    let admin = named_folder(&dot_git, "gitdir:", worktree)?;
    let commondir = admin.join("commondir");
    // Git's own rule: a git folder with no commondir is its own common
    // git dir. Only a folder that looks like a git folder is taken as one,
    // so a .git file naming any other folder fails. Any other fault in
    // looking for commondir fails too.
    let common = match std::fs::symlink_metadata(&commondir) {
        Ok(_) => named_folder(&commondir, "", &admin)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !is_git_folder(&admin) {
                return Err(unprotected(
                    &admin,
                    "is not a git folder: it has no commondir and no HEAD file",
                ));
            }
            admin.clone()
        }
        Err(err) => {
            return Err(unprotected(
                &commondir,
                &format!("could not be looked at ({err})"),
            ));
        }
    };
    for path in [&admin, &common] {
        literal(path, &path.to_string_lossy())?;
    }
    let existing = existing(&common, Some(&admin))?;
    let own_modules = if admin == common {
        Vec::new()
    } else {
        module_folders(&admin)?
    };
    Ok(Checkout::Linked {
        admin,
        common,
        existing,
        own_modules,
    })
}

/// Whether `folder` holds a `HEAD` file, a plain file, as every git
/// folder does.
fn is_git_folder(folder: &Path) -> bool {
    std::fs::symlink_metadata(folder.join("HEAD")).is_ok_and(|meta| meta.is_file())
}

/// Fails, naming `path`, when `text`, its path or name as the install
/// writes it, holds a character a rule would read as a pattern, or a
/// control character.
pub(crate) fn literal(path: &Path, text: &str) -> Result<(), CheckoutError> {
    if text.contains(PATTERN_CHARS) || text.chars().any(char::is_control) {
        return Err(unprotected(
            path,
            "holds a character a permission rule or a sandbox path would read \
             as a pattern",
        ));
    }
    Ok(())
}

/// What the repository's own git folder, `git_dir`, holds: each folder
/// under its `worktrees` but `own`, and the submodule git folders under
/// its `modules` and under each of those folders' ([`module_folders`]).
///
/// # Errors
///
/// A [`CheckoutError`] naming the folder at fault when [`folder_entries`]
/// fails for `worktrees`, when a folder there has a name that holds a
/// character a rule would read as a pattern, or when [`module_folders`]
/// fails.
fn existing(git_dir: &Path, own: Option<&Path>) -> Result<Existing, CheckoutError> {
    let worktrees = git_dir.join(WORKTREES);
    let mut admin_folders = Vec::new();
    for (name, path) in folder_entries(&worktrees)?.unwrap_or_default() {
        if own == Some(path.as_path()) {
            continue;
        }
        match literal(&path, &name) {
            Ok(()) => admin_folders.push(name),
            // A name a rule would read as a pattern (git allows `wt(2)`)
            // is left to the `worktrees/*` pattern, as a folder added after
            // the install is, rather than failing every install in the
            // repository; but not one holding a control character, nor one
            // holding submodule git folders, which no pattern would reach.
            Err(err) => {
                if name.chars().any(char::is_control) || !module_folders(&path)?.is_empty() {
                    return Err(err);
                }
            }
        }
    }
    let mut modules = module_folders(git_dir)?;
    for name in &admin_folders {
        let rel = format!("{WORKTREES}/{name}");
        let found = module_folders(&git_dir.join(&rel))?;
        modules.extend(found.into_iter().map(|path| format!("{rel}/{path}")));
    }
    Ok(Existing {
        admin_folders,
        modules,
    })
}

/// The name and path of each folder in `folder`, in name order, leaving
/// out what is not a folder; `None` when `folder` is not there. The
/// sandbox matches real paths, so a symbolic link to a folder, whose
/// files a path through the link would not cover, is refused, and one to
/// anything else, or to nothing, is left out with the other files.
///
/// # Errors
///
/// A [`CheckoutError`] naming the folder at fault when `folder` cannot be
/// looked at or listed or is a symbolic link or not a folder, or when it
/// holds a symbolic link to a folder or a folder whose name is not UTF-8.
fn folder_entries(folder: &Path) -> Result<Option<Vec<(String, PathBuf)>>, CheckoutError> {
    match std::fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_symlink() => return Err(unprotected(folder, "is a symbolic link")),
        Ok(meta) if !meta.is_dir() => return Err(unprotected(folder, "is not a folder")),
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(unprotected(
                folder,
                &format!("could not be looked at ({err})"),
            ));
        }
    }
    let unlisted =
        |err: std::io::Error| unprotected(folder, &format!("could not be listed ({err})"));
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(unlisted)? {
        let entry = entry.map_err(unlisted)?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|err| unprotected(&path, &format!("could not be looked at ({err})")))?;
        if kind.is_symlink() {
            if std::fs::metadata(&path).is_ok_and(|meta| meta.is_dir()) {
                return Err(unprotected(&path, "is a symbolic link to a folder"));
            }
            continue;
        }
        if !kind.is_dir() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| unprotected(&path, "has a name that is not UTF-8"))?;
        found.push((name, path));
    }
    found.sort();
    Ok(Some(found))
}

/// The path, relative to `git_dir`, of each submodule git folder under its
/// `modules`, at any depth, in order: every folder there is looked
/// through, a git folder's included, since a submodule's name may hold a
/// `/` and so sit inside another's git folder, and each folder that
/// [`may_be_git_folder`] is taken as one.
///
/// # Errors
///
/// As [`folder_entries`], for any folder looked through; when a git folder
/// found has a path that holds a character a rule would read as a pattern;
/// and when a folder is more than [`MAX_DEPTH`] folders below `modules`.
fn module_folders(git_dir: &Path) -> Result<Vec<String>, CheckoutError> {
    let mut found = Vec::new();
    let mut to_look = vec![(git_dir.join(MODULES), MODULES.to_owned(), 0)];
    while let Some((folder, rel, depth)) = to_look.pop() {
        let Some(entries) = folder_entries(&folder)? else {
            continue;
        };
        for (name, path) in entries {
            if depth >= MAX_DEPTH {
                return Err(unprotected(
                    &path,
                    "is too many folders deep to be looked through",
                ));
            }
            let rel = format!("{rel}/{name}");
            if may_be_git_folder(&path) {
                literal(&path, &rel)?;
                found.push(rel.clone());
            }
            to_look.push((path, rel, depth + 1));
        }
    }
    found.sort();
    Ok(found)
}

/// Whether `folder` has the shape git looks for in a git folder, loosely,
/// so as to name a folder too many rather than one too few: a `HEAD` that
/// is not a folder (a symbolic link counts, as git writes one under
/// `core.preferSymlinkRefs`), and an `objects` folder or, for a linked
/// worktree's admin folder, a `commondir`. A `logs` folder, which holds a
/// `HEAD` file too, has neither.
fn may_be_git_folder(folder: &Path) -> bool {
    let is = |name: &str, want_folder: bool| {
        std::fs::symlink_metadata(folder.join(name)).is_ok_and(|meta| meta.is_dir() == want_folder)
    };
    is("HEAD", false) && (is("objects", true) || is("commondir", false))
}

/// The real path of the folder the first line of `file` names after
/// `prefix`, relative to `base` when not absolute.
fn named_folder(file: &Path, prefix: &str, base: &Path) -> Result<PathBuf, CheckoutError> {
    let text = std::fs::read_to_string(file)
        .map_err(|err| unprotected(file, &format!("could not be read ({err})")))?;
    let named = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(prefix))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| unprotected(file, "does not name a folder on its first line"))?;
    let path = base.join(named);
    let real = std::fs::canonicalize(&path).map_err(|err| {
        unprotected(
            file,
            &format!("names {}, which could not be found ({err})", path.display()),
        )
    })?;
    if !real.is_dir() {
        return Err(unprotected(
            file,
            &format!("names {}, which is not a folder", real.display()),
        ));
    }
    Ok(real)
}

/// The paths of the git files the install protects in `checkout`, each
/// with whether it is a folder, once each in this order. In a plain
/// checkout, and in a folder with no repository, the paths of `./.git`
/// ([`git_dir_paths`]), relative to the worktree. In a linked worktree its
/// `.git` file, then its own [`ADMIN_FILES`], then, when the admin folder
/// is not the common git dir, the [`GIT_DIR_FILES`] of every submodule git
/// folder under its `modules`, by a pattern and by path, then the paths of
/// the common git dir, all by absolute path. When the admin folder is the
/// common git dir, only its admin files that are not among the
/// [`GIT_DIR_FILES`] come before the common git dir's paths, so none is
/// named twice.
fn git_paths(checkout: &Checkout) -> Vec<(String, bool)> {
    let mut paths = Vec::new();
    match checkout {
        Checkout::NoRepository => git_dir_paths(&mut paths, "./.git", &Existing::default()),
        Checkout::Plain(existing) => git_dir_paths(&mut paths, "./.git", existing),
        Checkout::Linked {
            admin,
            common,
            existing,
            own_modules,
        } => {
            paths.push(("./.git".to_owned(), false));
            let own = ADMIN_FILES
                .iter()
                .filter(|file| admin != common || !GIT_DIR_FILES.contains(file));
            let admin_text = admin.to_string_lossy();
            paths.extend(own.map(|file| (format!("{admin_text}/{file}"), false)));
            if admin != common {
                let modules = std::iter::once(format!("{admin_text}/{MODULES}/*"))
                    .chain(own_modules.iter().map(|rel| format!("{admin_text}/{rel}")));
                for folder in modules {
                    paths.extend(git_dir_files(&folder));
                }
            }
            git_dir_paths(&mut paths, &common.to_string_lossy(), existing);
        }
    }
    paths
}

/// The [`GIT_DIR_FILES`] of the git folder `folder`, each with whether it
/// is a folder.
fn git_dir_files(folder: &str) -> impl Iterator<Item = (String, bool)> + '_ {
    GIT_DIR_FILES
        .iter()
        .map(move |file| (format!("{folder}/{file}"), *file == "hooks"))
}

/// Adds the paths of a repository's own git folder, `git_dir`, to `paths`:
/// its [`GIT_DIR_FILES`]; the [`ADMIN_FILES`] of every admin folder under
/// it, by a pattern that matches any one folder name, then of each of
/// `existing`'s admin folders by name; then the [`GIT_DIR_FILES`] of every
/// submodule's git folder one folder down under its `modules` and under
/// each admin folder's, by patterns, then of each of `existing`'s
/// submodule git folders, at any depth, by path.
fn git_dir_paths(paths: &mut Vec<(String, bool)>, git_dir: &str, existing: &Existing) {
    paths.extend(git_dir_files(git_dir));
    let admin_folders = existing.admin_folders.iter().map(String::as_str);
    for folder in std::iter::once("*").chain(admin_folders) {
        paths.extend(
            ADMIN_FILES
                .iter()
                .map(|file| (format!("{git_dir}/{WORKTREES}/{folder}/{file}"), false)),
        );
    }
    let modules = [
        format!("{git_dir}/{MODULES}/*"),
        format!("{git_dir}/{WORKTREES}/*/{MODULES}/*"),
    ]
    .into_iter()
    .chain(
        existing
            .modules
            .iter()
            .map(|rel| format!("{git_dir}/{rel}")),
    );
    for folder in modules {
        paths.extend(git_dir_files(&folder));
    }
}

/// The sandbox paths a sandboxed command may not write: the files the
/// install protects, relative to the worktree (a leading `./` anchors a
/// sandbox path in the local settings at the session's working folder);
/// then cargo's folders it builds from, [`CARGO_LOCKED`]; then the checkout's
/// git files (a leading `/` is the root of the disk in a sandbox path, a
/// folder covers all it holds, and a `*` matches any one folder name).
pub fn deny_write(checkout: &Checkout) -> impl Iterator<Item = String> {
    crate::install::PROTECTED
        .iter()
        .map(|path| format!("./{path}"))
        .chain(CARGO_LOCKED.iter().map(|path| (*path).to_owned()))
        .chain(git_paths(checkout).into_iter().map(|(path, _)| path))
}

/// The `Edit` deny rules matching the git entries of [`deny_write`], for
/// the file tools, which run outside the sandbox. In a permission rule a
/// single leading `/` anchors at the session's working folder, so a
/// `./` path becomes `/...` and an absolute path `//...`; a folder gets
/// `/**`, and a `*` keeps matching any one folder name.
pub fn git_edit_rules(checkout: &Checkout) -> impl Iterator<Item = String> {
    git_paths(checkout).into_iter().map(|(path, folder)| {
        let rule = path
            .strip_prefix('.')
            .map_or_else(|| format!("/{path}"), std::borrow::ToOwned::to_owned);
        if folder {
            format!("Edit({rule}/**)")
        } else {
            format!("Edit({rule})")
        }
    })
}

/// The deny rules for the file tools, which run outside the sandbox: a
/// `Read` rule for each of [`CREDENTIALS`], and for a folder a second one
/// for what it holds, so Read, and Grep and Glob, which Claude Code checks
/// against `Read` rules, cannot read them; then an `Edit` rule keeping the
/// file tools off every session's env file, and one for what each of
/// [`CARGO_LOCKED`] holds.
pub fn file_tool_deny_rules() -> impl Iterator<Item = String> {
    CREDENTIALS
        .iter()
        .flat_map(|(path, folder)| {
            let mut rules = vec![format!("Read({path})")];
            if *folder {
                rules.push(format!("Read({path}/**)"));
            }
            rules
        })
        .chain(
            std::iter::once(SESSION_ENV)
                .chain(CARGO_LOCKED)
                .map(|path| format!("Edit({path}/**)")),
        )
}

/// Puts the sandbox block into `settings`: each of [`SWITCHES`] and the
/// strict allowlist set to its value, and each list entry added where the
/// list lacks it, keeping every entry a project added and the order of
/// every key. `checkout` is what kind of git checkout the worktree is
/// ([`checkout`]). The work is done on a copy, so a
/// block of an odd shape leaves `settings` as it was.
pub fn add_sandbox(settings: &mut Json, checkout: &Checkout) -> Result<(), String> {
    let mut copy = settings.clone();
    fill(&mut copy, checkout)?;
    *settings = copy;
    Ok(())
}

/// [`add_sandbox`]'s work, which may stop part way.
fn fill(settings: &mut Json, checkout: &Checkout) -> Result<(), String> {
    let Json::Object(root) = settings else {
        return Err("does not hold a JSON object; left as it is".to_owned());
    };
    let sandbox = object(root, "sandbox", "sandbox")?;
    for (key, value) in SWITCHES {
        if let Some(have) = entry(sandbox, key, || Json::Bool(value)) {
            *have = Json::Bool(value);
        }
    }
    let filesystem = object(sandbox, "filesystem", "sandbox.filesystem")?;
    let paths = CREDENTIALS.iter().map(|(path, _)| (*path).to_owned());
    add_all(filesystem, "denyRead", "sandbox.filesystem", paths)?;
    let paths = ALLOW_WRITE.iter().map(|path| (*path).to_owned());
    add_all(filesystem, "allowWrite", "sandbox.filesystem", paths)?;
    add_all(
        filesystem,
        "denyWrite",
        "sandbox.filesystem",
        deny_write(checkout),
    )?;
    let network = object(sandbox, "network", "sandbox.network")?;
    let hosts = ALLOWED_DOMAINS.iter().map(|host| (*host).to_owned());
    add_all(network, "allowedDomains", "sandbox.network", hosts)?;
    if let Some((_, Json::Array(list))) =
        network.iter_mut().find(|(key, _)| key == "allowedDomains")
    {
        list.retain(|host| !host.as_str().is_some_and(reaches_github_api));
    }
    if let Some(have) = entry(network, STRICT_ALLOWLIST, || Json::Bool(true)) {
        *have = Json::Bool(true);
    }
    Ok(())
}

/// The object at `key`, made empty when there is none; `name` is its full
/// name, for the refusal when it is something else.
fn object<'a>(
    entries: &'a mut Vec<(String, Json)>,
    key: &str,
    name: &str,
) -> Result<&'a mut Vec<(String, Json)>, String> {
    match entry(entries, key, || Json::Object(Vec::new())) {
        Some(Json::Object(inner)) => Ok(inner),
        _ => Err(format!(
            "has a {name} that is not a JSON object; left as it is"
        )),
    }
}

/// Adds each of `wanted` that the list at `key` in the object named
/// `parent` does not hold to its end, making the list when there is none.
fn add_all(
    object: &mut Vec<(String, Json)>,
    key: &str,
    parent: &str,
    wanted: impl Iterator<Item = String>,
) -> Result<(), String> {
    let Some(Json::Array(list)) = entry(object, key, || Json::Array(Vec::new())) else {
        return Err(format!(
            "has a {parent}.{key} that is not a list; left as it is"
        ));
    };
    for item in wanted {
        if !list.iter().any(|have| have.as_str() == Some(item.as_str())) {
            list.push(Json::String(item));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    fn j(value: serde_json::Value) -> Json {
        serde_json::from_value(value).unwrap()
    }

    fn sandbox_of(settings: &Json) -> serde_json::Value {
        serde_json::to_value(settings).unwrap()["sandbox"].clone()
    }

    #[test]
    fn writes_every_setting_into_an_empty_file() {
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        assert_eq!(
            sandbox_of(&settings),
            json!({
                "enabled": true,
                "failIfUnavailable": true,
                "autoAllowBashIfSandboxed": true,
                "allowUnsandboxedCommands": false,
                "enableWeakerNetworkIsolation": true,
                "filesystem": {
                    "denyRead": [
                        "~/.config/gh", "~/.ssh", "~/Library/Keychains", "~/.aws",
                        "~/.gnupg", "~/.docker", "~/.kube", "~/.config/gcloud",
                        "~/.netrc", "~/.git-credentials", "~/.config/git/credentials",
                        "~/.cargo/credentials.toml", "~/.cargo/credentials",
                        "~/.claude.json", "~/.claude/settings.json",
                        "~/.local/state/ostinato-agent"
                    ],
                    "allowWrite": ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"],
                    "denyWrite": [
                        "./.claude/settings.local.json",
                        "./.claude/ostinato-session",
                        "./.claude/settings.json",
                        // Cargo's folders it builds from, carved out of
                        // the allowWrite folders above.
                        "~/.cargo/registry/index",
                        "~/.cargo/registry/cache",
                        "~/.cargo/registry/src",
                        "~/.cargo/git/db",
                        "~/.cargo/git/checkouts",
                        // No repository yet: the entries a plain checkout
                        // with no linked worktrees gets.
                        "./.git/config",
                        "./.git/config.worktree",
                        "./.git/hooks",
                        "./.git/commondir",
                        "./.git/worktrees/*/commondir",
                        "./.git/worktrees/*/gitdir",
                        "./.git/worktrees/*/config.worktree",
                        "./.git/modules/*/config",
                        "./.git/modules/*/config.worktree",
                        "./.git/modules/*/hooks",
                        "./.git/modules/*/commondir",
                        "./.git/worktrees/*/modules/*/config",
                        "./.git/worktrees/*/modules/*/config.worktree",
                        "./.git/worktrees/*/modules/*/hooks",
                        "./.git/worktrees/*/modules/*/commondir"
                    ]
                },
                "network": {
                    "allowedDomains": [
                        "github.com", "crates.io", "index.crates.io", "static.crates.io"
                    ],
                    "strictAllowlist": true
                }
            })
        );
        // No command may run outside the sandbox: the install writes no
        // excludedCommands.
        assert!(sandbox_of(&settings).get("excludedCommands").is_none());
    }

    #[test]
    fn switches_are_set_every_time_whatever_they_held() {
        let mut settings = j(json!({ "sandbox": {
            "enabled": false,
            "failIfUnavailable": "no",
            "autoAllowBashIfSandboxed": null,
            "allowUnsandboxedCommands": true,
            "enableWeakerNetworkIsolation": false,
            "network": { "strictAllowlist": false }
        } }));
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        let sandbox = sandbox_of(&settings);
        for (key, value) in SWITCHES {
            assert_eq!(sandbox[key], value, "{key}");
        }
        assert_eq!(sandbox["network"]["strictAllowlist"], true);
    }

    #[test]
    fn keeps_a_projects_entries_and_adds_none_twice() {
        let mut settings = j(json!({ "sandbox": {
            "excludedCommands": ["docker *"],
            "filesystem": {
                "denyRead": ["~/secrets", "~/.ssh"],
                "allowWrite": ["~/Library/Developer/Xcode/DerivedData"],
                "allowRead": ["."]
            },
            "network": {
                "allowedDomains": ["dl.google.com", "github.com", "API.github.com", "*.github.com"],
                "allowMachLookup": ["com.apple.CoreSimulator.CoreSimulatorService"]
            }
        } }));
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        let once = settings.clone();
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        assert_eq!(settings, once);
        let sandbox = sandbox_of(&settings);
        // A project's own entries stay, first, in their order.
        assert_eq!(sandbox["excludedCommands"], json!(["docker *"]));
        assert_eq!(sandbox["filesystem"]["allowRead"], json!(["."]));
        assert_eq!(
            sandbox["network"]["allowMachLookup"],
            json!(["com.apple.CoreSimulator.CoreSimulatorService"])
        );
        let deny_read = sandbox["filesystem"]["denyRead"].as_array().unwrap();
        assert_eq!(deny_read[0], "~/secrets");
        assert_eq!(deny_read[1], "~/.ssh");
        assert_eq!(deny_read.len(), CREDENTIALS.len() + 1);
        assert_eq!(
            sandbox["filesystem"]["allowWrite"][0],
            "~/Library/Developer/Xcode/DerivedData"
        );
        assert_eq!(
            sandbox["filesystem"]["allowWrite"]
                .as_array()
                .unwrap()
                .len(),
            ALLOW_WRITE.len() + 1
        );
        let domains = sandbox["network"]["allowedDomains"].as_array().unwrap();
        assert_eq!(domains[0], "dl.google.com");
        assert_eq!(domains[1], "github.com");
        assert_eq!(domains.len(), ALLOWED_DOMAINS.len() + 1);
    }

    #[test]
    fn keeps_the_order_of_every_key() {
        let mut settings: Json = serde_json::from_str(
            r#"{"model":"opus","sandbox":{"network":{"allowedDomains":[]},"z":1,"enabled":false}}"#,
        )
        .unwrap();
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        let text = serde_json::to_string(&settings).unwrap();
        assert!(
            text.starts_with(r#"{"model":"opus","sandbox":{"network":{"allowedDomains":["#),
            "{text}"
        );
        assert!(text.contains(r#""z":1,"enabled":true,"#), "{text}");
    }

    #[test]
    fn leaves_a_block_of_an_odd_shape_alone() {
        for bad in [
            json!([]),
            json!({ "sandbox": true }),
            json!({ "sandbox": [] }),
            json!({ "sandbox": { "enabled": false, "filesystem": [] } }),
            json!({ "sandbox": { "network": "github.com" } }),
            json!({ "sandbox": { "filesystem": { "denyRead": "~/.ssh" } } }),
            json!({ "sandbox": { "filesystem": { "allowWrite": {} } } }),
            json!({ "sandbox": { "filesystem": { "denyWrite": null } } }),
            json!({ "sandbox": { "enabled": false, "network": { "allowedDomains": "github.com" } } }),
        ] {
            let mut settings = j(bad.clone());
            assert!(
                add_sandbox(&mut settings, &Checkout::NoRepository).is_err(),
                "{bad}"
            );
            assert_eq!(settings, j(bad));
        }
    }

    #[test]
    fn read_rules_cover_each_credential_and_a_folders_contents() {
        let rules: Vec<String> = file_tool_deny_rules().collect();
        assert!(rules.contains(&"Read(~/.ssh)".to_owned()));
        assert!(rules.contains(&"Read(~/.ssh/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.config/gh/**)".to_owned()));
        assert!(rules.contains(&"Read(~/Library/Keychains/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.netrc)".to_owned()));
        assert!(!rules.contains(&"Read(~/.netrc/**)".to_owned()));
        assert!(rules.contains(&"Read(~/.cargo/credentials.toml)".to_owned()));
        let folders = CREDENTIALS.iter().filter(|(_, folder)| *folder).count();
        assert_eq!(rules.len(), CREDENTIALS.len() + folders + 6);
        // The file tools may not change any session's env file, which
        // holds the token and runs before each command, nor cargo's
        // folders the owner's builds compile from.
        assert_eq!(
            rules[rules.len() - 6..],
            [
                "Edit(~/.claude/session-env/**)",
                "Edit(~/.cargo/registry/index/**)",
                "Edit(~/.cargo/registry/cache/**)",
                "Edit(~/.cargo/registry/src/**)",
                "Edit(~/.cargo/git/db/**)",
                "Edit(~/.cargo/git/checkouts/**)"
            ]
        );
        // Grep and Glob rules are accepted but never match, so none is
        // written.
        assert!(
            rules[..rules.len() - 6]
                .iter()
                .all(|rule| rule.starts_with("Read(~/"))
        );
    }

    #[test]
    fn cargos_build_folders_are_carved_out_of_its_writable_folders() {
        // Each denied folder sits inside a writable one, which the
        // denyWrite entry carves it out of.
        for denied in CARGO_LOCKED {
            assert!(
                ALLOW_WRITE
                    .iter()
                    .any(|allowed| denied.starts_with(&format!("{allowed}/"))),
                "{denied}"
            );
        }
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        let denied = deny_write_of(&settings);
        // The index, the downloaded crates, the unpacked sources, the git
        // databases and the git checkouts are each denied.
        for locked in [
            "~/.cargo/registry/index",
            "~/.cargo/registry/cache",
            "~/.cargo/registry/src",
            "~/.cargo/git/db",
            "~/.cargo/git/checkouts",
        ] {
            assert!(denied.contains(&locked.to_owned()), "{locked}");
        }
        // The writable folders themselves stay writable, and cargo deny's
        // advisories with them.
        for open in ["~/.cargo/registry", "~/.cargo/git", "~/.cargo/advisory-dbs"] {
            assert!(
                !denied
                    .iter()
                    .any(|path| path == open || open.starts_with(&format!("{path}/"))),
                "{open}"
            );
        }
        let allowed = &sandbox_of(&settings)["filesystem"]["allowWrite"];
        assert_eq!(*allowed, json!(ALLOW_WRITE));
    }

    #[test]
    fn cargo_entries_keep_a_projects_deny_write_and_are_added_once() {
        let mut settings = j(json!({ "sandbox": { "filesystem": {
            "denyWrite": ["~/.config/own", "~/.cargo/git/checkouts"]
        } } }));
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        let denied = deny_write_of(&settings);
        // The project's own entries stay first, in their order.
        assert_eq!(denied[..2], ["~/.config/own", "~/.cargo/git/checkouts"]);
        for path in CARGO_LOCKED {
            assert_eq!(
                denied.iter().filter(|have| *have == path).count(),
                1,
                "{path}"
            );
        }
        // Those the project lacked follow the install's own files.
        let src = denied
            .iter()
            .position(|p| p == "~/.cargo/registry/src")
            .unwrap();
        let marker = denied
            .iter()
            .position(|p| p == "./.claude/ostinato-session")
            .unwrap();
        assert!(src > marker, "{denied:?}");
    }

    /// A fresh scratch folder for one test, by its real path. The caller
    /// removes it.
    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("osti-sandbox-{}-{name}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn deny_write_of(settings: &Json) -> Vec<String> {
        sandbox_of(settings)["filesystem"]["denyWrite"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_linked_worktree_denies_its_git_file_and_the_admin_files_only() {
        let dir = scratch("linked");
        let common = dir.join("main/.git");
        let admin = common.join("worktrees/wt");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        // Another worktree's admin folder, and a stray file beside it,
        // which is no admin folder.
        std::fs::create_dir_all(common.join("worktrees/other")).unwrap();
        std::fs::write(common.join("worktrees/stray"), "").unwrap();
        // Submodule git folders: one whose name holds a slash, with one of
        // its own; one in the other worktree's admin folder; one in this
        // worktree's own.
        git_folder(&common.join("modules/vendor/lib"));
        git_folder(&common.join("modules/vendor/lib/modules/inner"));
        git_folder(&common.join("worktrees/other/modules/s"));
        git_folder(&admin.join("modules/own"));
        let worktree = dir.join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        // Relative, as `git worktree add --relative-paths` writes it.
        std::fs::write(worktree.join(".git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
        let found = checkout(&worktree).unwrap();
        assert_eq!(
            found,
            Checkout::Linked {
                admin: admin.clone(),
                common: common.clone(),
                existing: Existing {
                    // Its own admin folder is not among the others.
                    admin_folders: vec!["other".to_owned()],
                    modules: vec![
                        "modules/vendor/lib".to_owned(),
                        "modules/vendor/lib/modules/inner".to_owned(),
                        "worktrees/other/modules/s".to_owned(),
                    ],
                },
                own_modules: vec!["modules/own".to_owned()],
            }
        );
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &found).unwrap();
        add_sandbox(&mut settings, &found).unwrap();
        let admin_text = admin.to_string_lossy();
        let common_text = common.to_string_lossy();
        let mut want = vec![
            "./.claude/settings.local.json".to_owned(),
            "./.claude/ostinato-session".to_owned(),
            "./.claude/settings.json".to_owned(),
            "~/.cargo/registry/index".to_owned(),
            "~/.cargo/registry/cache".to_owned(),
            "~/.cargo/registry/src".to_owned(),
            "~/.cargo/git/db".to_owned(),
            "~/.cargo/git/checkouts".to_owned(),
            "./.git".to_owned(),
            format!("{admin_text}/commondir"),
            format!("{admin_text}/gitdir"),
            format!("{admin_text}/config.worktree"),
        ];
        // Its own submodules' git files, by pattern and by path.
        want.extend(four(&format!("{admin_text}/modules/*")));
        want.extend(four(&format!("{admin_text}/modules/own")));
        want.extend([
            format!("{common_text}/config"),
            format!("{common_text}/config.worktree"),
            format!("{common_text}/hooks"),
            // Git reads commondir in the common git dir too.
            format!("{common_text}/commondir"),
            // Every other worktree's admin files, by pattern.
            format!("{common_text}/worktrees/*/commondir"),
            format!("{common_text}/worktrees/*/gitdir"),
            format!("{common_text}/worktrees/*/config.worktree"),
            // And by name, for each there at install time.
            format!("{common_text}/worktrees/other/commondir"),
            format!("{common_text}/worktrees/other/gitdir"),
            format!("{common_text}/worktrees/other/config.worktree"),
        ]);
        // Every submodule's git files, by pattern, in the common git dir
        // and in every admin folder, then by path for each there.
        want.extend(four(&format!("{common_text}/modules/*")));
        want.extend(four(&format!("{common_text}/worktrees/*/modules/*")));
        want.extend(four(&format!("{common_text}/modules/vendor/lib")));
        want.extend(four(&format!(
            "{common_text}/modules/vendor/lib/modules/inner"
        )));
        want.extend(four(&format!("{common_text}/worktrees/other/modules/s")));
        assert_eq!(deny_write_of(&settings), want);
        // Never the admin folder or the common git dir itself, which hold
        // HEAD, the index, refs and objects that a commit writes.
        let denied = deny_write_of(&settings);
        assert!(!denied.contains(&admin_text.into_owned()));
        assert!(!denied.contains(&common_text.into_owned()));
        // An absolute gitdir line is read the same.
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        assert_eq!(checkout(&worktree).unwrap(), found);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The git entries of `settings`' denyWrite.
    fn git_entries(settings: &Json) -> Vec<String> {
        deny_write_of(settings)
            .into_iter()
            .filter(|p| p.contains(".git"))
            .collect()
    }

    /// The four entries of the git folder `folder`, in order.
    fn four(folder: &str) -> [String; 4] {
        [
            format!("{folder}/config"),
            format!("{folder}/config.worktree"),
            format!("{folder}/hooks"),
            format!("{folder}/commondir"),
        ]
    }

    /// Makes `folder` look like a git folder: a HEAD file and an objects
    /// folder in it.
    fn git_folder(folder: &Path) {
        std::fs::create_dir_all(folder.join("objects")).unwrap();
        std::fs::write(folder.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    }

    #[test]
    fn a_plain_checkout_and_a_folder_with_no_repository_deny_the_same_git_files() {
        let dir = scratch("plain");
        assert_eq!(checkout(&dir).unwrap(), Checkout::NoRepository);
        let mut none = j(json!({}));
        add_sandbox(&mut none, &Checkout::NoRepository).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let found = checkout(&dir).unwrap();
        assert_eq!(found, Checkout::Plain(Existing::default()));
        let mut plain = j(json!({}));
        add_sandbox(&mut plain, &found).unwrap();
        // The .git folder itself, HEAD, the index, refs and objects stay
        // writable, or commits fail; the files that move config or run
        // code do not, in .git and in every admin folder under it.
        assert_eq!(
            git_entries(&plain),
            [
                "./.git/config",
                "./.git/config.worktree",
                "./.git/hooks",
                "./.git/commondir",
                "./.git/worktrees/*/commondir",
                "./.git/worktrees/*/gitdir",
                "./.git/worktrees/*/config.worktree",
                "./.git/modules/*/config",
                "./.git/modules/*/config.worktree",
                "./.git/modules/*/hooks",
                "./.git/modules/*/commondir",
                "./.git/worktrees/*/modules/*/config",
                "./.git/worktrees/*/modules/*/config.worktree",
                "./.git/worktrees/*/modules/*/hooks",
                "./.git/worktrees/*/modules/*/commondir",
            ]
        );
        // With no repository yet, the same entries.
        assert_eq!(git_entries(&none), git_entries(&plain));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_admin_folder_there_at_install_time_is_also_named() {
        let dir = scratch("plain-admin-folders");
        let worktrees = dir.join(".git/worktrees");
        // Made out of order: the entries come in name order.
        for name in ["b", "a"] {
            std::fs::create_dir_all(worktrees.join(name)).unwrap();
        }
        std::fs::write(worktrees.join("stray"), "").unwrap();
        let found = checkout(&dir).unwrap();
        assert_eq!(
            found,
            Checkout::Plain(Existing {
                admin_folders: vec!["a".to_owned(), "b".to_owned()],
                modules: Vec::new(),
            })
        );
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &found).unwrap();
        add_sandbox(&mut settings, &found).unwrap();
        // Named as well as matched, so the sandbox refuses renaming the
        // folder aside; after the pattern and before the submodules.
        assert_eq!(
            git_entries(&settings),
            [
                "./.git/config",
                "./.git/config.worktree",
                "./.git/hooks",
                "./.git/commondir",
                "./.git/worktrees/*/commondir",
                "./.git/worktrees/*/gitdir",
                "./.git/worktrees/*/config.worktree",
                "./.git/worktrees/a/commondir",
                "./.git/worktrees/a/gitdir",
                "./.git/worktrees/a/config.worktree",
                "./.git/worktrees/b/commondir",
                "./.git/worktrees/b/gitdir",
                "./.git/worktrees/b/config.worktree",
                "./.git/modules/*/config",
                "./.git/modules/*/config.worktree",
                "./.git/modules/*/hooks",
                "./.git/modules/*/commondir",
                "./.git/worktrees/*/modules/*/config",
                "./.git/worktrees/*/modules/*/config.worktree",
                "./.git/worktrees/*/modules/*/hooks",
                "./.git/worktrees/*/modules/*/commondir",
            ]
        );
        // A folder name a rule would read as a pattern, which git allows
        // (`git worktree add ../wt(3)`), is not named and does not fail
        // the install: the `worktrees/*` pattern covers it, as it covers a
        // folder added later. What is found is the same as without it.
        for odd in ["odd*", "wt(3)", "a[1]", "b{2}", "c\\4"] {
            let odd = worktrees.join(odd);
            std::fs::create_dir_all(&odd).unwrap();
            assert_eq!(checkout(&dir).unwrap(), found, "{}", odd.display());
            std::fs::remove_dir_all(&odd).unwrap();
        }
        // But one holding a submodule git folder still fails, since the
        // patterns reach only one level below it, and so does a control
        // character.
        let odd = worktrees.join("wt(3)");
        let sub = odd.join("modules/a");
        std::fs::create_dir_all(sub.join("objects")).unwrap();
        std::fs::write(sub.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, odd);
        assert!(err.why.contains("pattern"), "{err}");
        std::fs::remove_dir_all(&odd).unwrap();
        let odd = worktrees.join("wt\u{7}");
        std::fs::create_dir_all(&odd).unwrap();
        assert_eq!(checkout(&dir).unwrap_err().path, odd);
        std::fs::remove_dir_all(&odd).unwrap();
        // So does a symbolic link, which git never puts there.
        let link = worktrees.join("link");
        std::os::unix::fs::symlink(worktrees.join("a"), &link).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, link);
        assert!(err.why.starts_with("is a symbolic link"), "{err}");
        std::fs::remove_file(&link).unwrap();
        // A worktrees that is not a folder, or is a symbolic link, whose
        // entries would not be where the sandbox looks, fails, naming it.
        std::fs::rename(&worktrees, dir.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(dir.join("elsewhere"), &worktrees).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, worktrees);
        assert_eq!(err.why, format!("is a symbolic link, {UNPROTECTED}"));
        std::fs::remove_file(&worktrees).unwrap();
        std::fs::write(&worktrees, "").unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, worktrees);
        assert!(err.why.starts_with("is not a folder"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_submodule_git_folder_there_at_install_time_is_named_at_any_depth() {
        let dir = scratch("plain-modules");
        let git = dir.join(".git");
        git_folder(&git.join("modules/a"));
        git_folder(&git.join("modules/a/modules/b"));
        // A submodule named after its path, vendor/lib: vendor is no git
        // folder, so it is looked through.
        git_folder(&git.join("modules/vendor/lib"));
        // Submodules a and a/c: a/c sits inside a's git folder, which is
        // looked through as well as its modules.
        git_folder(&git.join("modules/a/c"));
        // A HEAD planted above a real submodule git folder hides nothing.
        git_folder(&git.join("modules/x"));
        git_folder(&git.join("modules/x/y/z"));
        // A git folder whose HEAD is a symbolic link counts as one.
        std::fs::create_dir_all(git.join("modules/linked/objects")).unwrap();
        std::os::unix::fs::symlink(git.join("modules/a/HEAD"), git.join("modules/linked/HEAD"))
            .unwrap();
        // An odd name that is no git folder and holds none does not fail:
        // nothing is written for it.
        std::fs::create_dir_all(git.join("modules/a/refs/odd*")).unwrap();
        // A logs folder holds a HEAD file but is no git folder; a linked
        // worktree's admin folder, with a commondir and no objects, is.
        std::fs::create_dir_all(git.join("modules/a/logs")).unwrap();
        std::fs::write(git.join("modules/a/logs/HEAD"), "").unwrap();
        let sub_admin = git.join("modules/a/worktrees/w");
        std::fs::create_dir_all(&sub_admin).unwrap();
        std::fs::write(sub_admin.join("HEAD"), "").unwrap();
        std::fs::write(sub_admin.join("commondir"), "../..\n").unwrap();
        // Nor does a symbolic link to a file, such as a hook.
        std::fs::create_dir_all(git.join("modules/a/hooks")).unwrap();
        std::os::unix::fs::symlink(
            git.join("modules/a/HEAD"),
            git.join("modules/a/hooks/pre-commit"),
        )
        .unwrap();
        // One in an admin folder.
        git_folder(&git.join("worktrees/wt/modules/s"));
        std::fs::write(git.join("modules/stray"), "").unwrap();
        let found = checkout(&dir).unwrap();
        assert_eq!(
            found,
            Checkout::Plain(Existing {
                admin_folders: vec!["wt".to_owned()],
                modules: vec![
                    "modules/a".to_owned(),
                    "modules/a/c".to_owned(),
                    "modules/a/modules/b".to_owned(),
                    "modules/a/worktrees/w".to_owned(),
                    "modules/linked".to_owned(),
                    "modules/vendor/lib".to_owned(),
                    "modules/x".to_owned(),
                    "modules/x/y/z".to_owned(),
                    "worktrees/wt/modules/s".to_owned(),
                ],
            })
        );
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &found).unwrap();
        let entries = git_entries(&settings);
        // Named after both patterns, so none can be renamed aside, nor
        // can a folder holding one.
        let named: Vec<String> = [
            "./.git/modules/a",
            "./.git/modules/a/c",
            "./.git/modules/a/modules/b",
            "./.git/modules/a/worktrees/w",
            "./.git/modules/linked",
            "./.git/modules/vendor/lib",
            "./.git/modules/x",
            "./.git/modules/x/y/z",
            "./.git/worktrees/wt/modules/s",
        ]
        .iter()
        .flat_map(|folder| four(folder))
        .collect();
        assert_eq!(entries[entries.len() - named.len()..], named[..]);
        let mut rules = git_edit_rules(&found);
        assert!(rules.any(|rule| rule == "Edit(/.git/modules/a/modules/b/hooks/**)"));

        // A symbolic link to a folder anywhere looked through fails,
        // naming it.
        let link = git.join("modules/vendor/link");
        std::os::unix::fs::symlink(git.join("modules/a"), &link).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, link);
        assert!(err.why.starts_with("is a symbolic link"), "{err}");
        std::fs::remove_file(&link).unwrap();
        // So does a git folder whose path a rule would read as a pattern.
        let odd = git.join("modules/a/modules/odd[1]");
        git_folder(&odd);
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, odd);
        assert!(err.why.contains("pattern"), "{err}");
        std::fs::remove_dir_all(&odd).unwrap();
        // And a modules that is a symbolic link.
        let modules = git.join("modules/a/modules");
        std::fs::rename(&modules, dir.join("moved")).unwrap();
        std::os::unix::fs::symlink(dir.join("moved"), &modules).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, modules);
        std::fs::remove_file(&modules).unwrap();
        std::fs::remove_dir_all(dir.join("moved")).unwrap();
        // Folders deeper than the walk goes fail, naming the first too
        // deep; one less is fine.
        let mut deep = git.join("modules/deep");
        for _ in 1..MAX_DEPTH {
            deep.push("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        assert!(checkout(&dir).is_ok());
        std::fs::create_dir_all(deep.join("d")).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, deep.join("d"));
        assert!(err.why.starts_with("is too many folders deep"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_git_folder_with_no_commondir_is_its_own_common_git_dir() {
        // A submodule's .git file, or one git clone --separate-git-dir
        // writes, names a git folder that has no commondir.
        let dir = scratch("no-commondir");
        let git_dir = dir.join("main/.git/modules/sub");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let worktree = dir.join("main/sub");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
        let found = checkout(&worktree).unwrap();
        assert_eq!(
            found,
            Checkout::Linked {
                admin: git_dir.clone(),
                common: git_dir.clone(),
                existing: Existing::default(),
                own_modules: Vec::new(),
            }
        );
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &found).unwrap();
        let git = git_dir.to_string_lossy();
        // Each file once, though the folder is both admin and common: of
        // its admin files only gitdir comes before its own git files.
        // The superproject's git folder gets no entries.
        assert_eq!(
            git_entries(&settings),
            [
                "./.git".to_owned(),
                format!("{git}/gitdir"),
                format!("{git}/config"),
                format!("{git}/config.worktree"),
                format!("{git}/hooks"),
                format!("{git}/commondir"),
                format!("{git}/worktrees/*/commondir"),
                format!("{git}/worktrees/*/gitdir"),
                format!("{git}/worktrees/*/config.worktree"),
                format!("{git}/modules/*/config"),
                format!("{git}/modules/*/config.worktree"),
                format!("{git}/modules/*/hooks"),
                format!("{git}/modules/*/commondir"),
                format!("{git}/worktrees/*/modules/*/config"),
                format!("{git}/worktrees/*/modules/*/config.worktree"),
                format!("{git}/worktrees/*/modules/*/hooks"),
                format!("{git}/worktrees/*/modules/*/commondir"),
            ]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_commondir_that_cannot_be_looked_at_or_read_fails() {
        let dir = scratch("bad-commondir");
        let admin = dir.join("admin");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: ./admin\n").unwrap();
        // A commondir that is a link to nothing is there, but cannot be
        // read: not taken as missing.
        std::os::unix::fs::symlink(dir.join("nowhere"), admin.join("commondir")).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, admin.join("commondir"));
        assert!(err.why.starts_with("could not be read ("), "{err}");
        std::fs::remove_file(admin.join("commondir")).unwrap();
        // An admin folder that cannot be searched: whether commondir is
        // there cannot be told, which is not the same as its being missing.
        // This assumes the tests do not run as root, which could search it.
        std::fs::set_permissions(
            &admin,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o600),
        )
        .unwrap();
        let err = checkout(&dir);
        std::fs::set_permissions(
            &admin,
            <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755),
        )
        .unwrap();
        let err = err.unwrap_err();
        assert_eq!(err.path, admin.join("commondir"));
        assert!(err.why.starts_with("could not be looked at ("), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn each_error_names_the_file_at_fault_once() {
        let dir = scratch("error-text");
        let admin = dir.join("admin");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: ./admin\n").unwrap();
        std::fs::write(admin.join("commondir"), "../nowhere\n").unwrap();
        // The fault is in commondir, so commondir is named, not .git.
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, admin.join("commondir"));
        let text = err.to_string();
        let commondir = admin.join("commondir").display().to_string();
        assert!(
            text.starts_with(&format!(
                "{commondir} names {}/../nowhere, which could not be found (",
                admin.display()
            )),
            "{text}"
        );
        assert!(
            text.ends_with("), so the worktree's git files could not be protected"),
            "{text}"
        );
        assert_eq!(text.matches(&commondir).count(), 1, "{text}");
        assert!(!text.contains(&format!("{}/.git", dir.display())), "{text}");
        // A fault in the .git file names the .git file, once.
        std::fs::write(dir.join(".git"), "not a gitdir line\n").unwrap();
        let dot_git = dir.join(".git").display().to_string();
        assert_eq!(
            checkout(&dir).unwrap_err().to_string(),
            format!(
                "{dot_git} does not name a folder on its first line, so the \
                 worktree's git files could not be protected"
            )
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_git_entry_that_cannot_be_trusted_fails() {
        let dir = scratch("bad-git-file");
        std::fs::write(dir.join("a-file"), "").unwrap();
        for text in [
            "not a gitdir line\n",
            "gitdir:\n",
            "gitdir: ./missing\n",
            "gitdir: ./a-file\n",
        ] {
            std::fs::write(dir.join(".git"), text).unwrap();
            let err = checkout(&dir).unwrap_err();
            assert_eq!(err.path, dir.join(".git"), "{text}");
            assert!(err.why.contains("could not be protected"), "{text}: {err}");
        }
        // A .git file naming an ordinary folder, with no commondir and no
        // HEAD file, is not taken as naming a git folder.
        let admin = dir.join("admin");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::write(dir.join(".git"), "gitdir: ./admin\n").unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, admin);
        assert!(err.why.starts_with("is not a git folder: "), "{err}");
        // Nor is one whose HEAD is a folder, or a symbolic link to a file.
        std::fs::create_dir_all(admin.join("HEAD")).unwrap();
        assert_eq!(checkout(&dir).unwrap_err().path, admin);
        std::fs::remove_dir_all(admin.join("HEAD")).unwrap();
        std::os::unix::fs::symlink(dir.join("a-file"), admin.join("HEAD")).unwrap();
        assert_eq!(checkout(&dir).unwrap_err().path, admin);
        std::fs::remove_file(admin.join("HEAD")).unwrap();
        // With a HEAD file it is its own common git dir.
        std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert!(matches!(
            checkout(&dir).unwrap(),
            Checkout::Linked { common, .. } if common == admin
        ));
        // A commondir that names no folder.
        std::fs::write(dir.join("admin/commondir"), "../a-file\n").unwrap();
        std::fs::write(dir.join(".git"), "gitdir: ./admin\n").unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, dir.join("admin/commondir"));
        assert!(err.why.contains("which is not a folder"), "{err}");
        // A path a rule would read as a pattern, or as an escape.
        for odd in ["odd[1]", "odd*", "odd\\1"] {
            let odd_dir = dir.join(odd);
            std::fs::create_dir_all(&odd_dir).unwrap();
            std::fs::write(odd_dir.join("commondir"), ".\n").unwrap();
            std::fs::write(dir.join(".git"), format!("gitdir: ./{odd}\n")).unwrap();
            let err = checkout(&dir).unwrap_err();
            assert_eq!(err.path, odd_dir, "{odd}");
            assert!(err.why.contains("pattern"), "{err}");
        }
        // A .git that is a symbolic link, even to a folder, is refused.
        std::fs::remove_file(dir.join(".git")).unwrap();
        std::os::unix::fs::symlink(dir.join("admin"), dir.join(".git")).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, dir.join(".git"));
        assert!(err.why.contains("symbolic link"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rustups_host_is_not_allowed() {
        // A sandboxed command may not write ~/.rustup, so the host that
        // serves toolchains would only invite a failing download.
        assert!(!ALLOWED_DOMAINS.contains(&"static.rust-lang.org"));
        assert!(!ALLOW_WRITE.iter().any(|path| path.contains("rustup")));
    }

    #[test]
    fn every_entry_that_reaches_githubs_api_is_dropped() {
        for host in [
            "api.github.com",
            "API.GitHub.com",
            "api.github.com.",
            "uploads.github.com",
            "*",
            "*.com",
            "*.github.com",
            "**.github.com",
            "*github.com",
            "*.api.github.com",
            "*.COM.",
        ] {
            assert!(reaches_github_api(host), "{host}");
        }
        for host in [
            "github.com",
            "GitHub.com.",
            "crates.io",
            "*.crates.io",
            "dl.google.com",
        ] {
            assert!(!reaches_github_api(host), "{host}");
        }
        let mut settings = j(json!({ "sandbox": { "network": {
            "allowedDomains": ["*", "*.com", "**.github.com", "api.github.com.", "crates.io"]
        } } }));
        add_sandbox(&mut settings, &Checkout::NoRepository).unwrap();
        let hosts = &sandbox_of(&settings)["network"]["allowedDomains"];
        assert_eq!(
            hosts,
            &json!([
                "crates.io",
                "github.com",
                "index.crates.io",
                "static.crates.io"
            ])
        );
    }

    #[test]
    fn the_agent_workdir_is_one_of_the_denied_folders() {
        assert!(CREDENTIALS.contains(&(AGENT_WORKDIR, true)));
        let home = scratch("agent-workdir");
        let folder = agent_workdir(&home).unwrap();
        assert_eq!(folder, home.join(".local/state/ostinato-agent"));
        let mode = std::fs::metadata(&folder).unwrap().permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o700
        );
        assert_eq!(agent_workdir(&home).unwrap(), folder);
        let linked = scratch("agent-workdir-link");
        std::fs::create_dir_all(linked.join(".local/state")).unwrap();
        std::os::unix::fs::symlink(&folder, linked.join(".local/state/ostinato-agent")).unwrap();
        assert!(agent_workdir(&linked).is_err());
    }
}
