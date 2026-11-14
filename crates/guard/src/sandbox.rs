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
pub const CREDENTIALS: [(&str, bool); 15] = [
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
];

/// Folders outside the worktree that cargo writes to while it builds and
/// while `cargo deny` fetches its advisories.
pub const ALLOW_WRITE: [&str; 3] = ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"];

/// The hosts a sandboxed command may reach: GitHub, for gh, git and the
/// advisory database, and the crates hosts, for cargo. Not rustup's: a
/// sandboxed command may not write `~/.rustup`, whose toolchains run
/// outside the sandbox too, so the pinned toolchain is installed
/// beforehand.
pub const ALLOWED_DOMAINS: [&str; 5] = [
    "github.com",
    "api.github.com",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
];

/// The folder of every session's env file, which holds the agent's token
/// and is run before each shell command, so the file tools may not change
/// it (docs/guards.md, "Why the token is written down").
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
/// folder under it too, through a pattern, since the owner's git status
/// in the repository looks into each submodule and reads its config.
pub const GIT_DIR_FILES: [&str; 4] = ["config", "config.worktree", "hooks", "commondir"];

/// The folder in a repository's own git folder that holds each linked
/// worktree's admin folder.
const WORKTREES: &str = "worktrees";

/// The folder in a repository's own git folder that holds each submodule's
/// git folder.
const MODULES: &str = "modules";

/// What kind of git checkout the worktree is, as far as the install's
/// protection goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkout {
    /// No `.git` at all. It gets the same entries as a plain checkout with
    /// no linked worktrees, so a repository made there inside the session
    /// would start with its config and hooks protected; in practice the
    /// sandbox refuses `git init` there (docs/guards.md).
    NoRepository,
    /// A `.git` folder: a plain checkout.
    Plain {
        /// The name of each admin folder under `.git/worktrees` at install
        /// time, in order.
        admin_folders: Vec<String>,
    },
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
        /// The name of each other admin folder under `<common>/worktrees`
        /// at install time, in order; never `admin`'s own.
        admin_folders: Vec<String>,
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
/// long as it holds a `HEAD` file, as every git folder does. The admin
/// folders under the repository's git folder are listed by name.
///
/// # Errors
///
/// A [`CheckoutError`] naming the file or folder at fault when `.git` is a
/// symbolic link or something other than a file or a folder, when it
/// cannot be looked at, when it is a file that does not name a folder,
/// when `commondir` cannot be looked at or does not name a folder, when
/// the folder `.git` names has no `commondir` and no `HEAD` file, when
/// either folder's path holds a character a rule would read as a pattern,
/// or when the git folder's `worktrees` cannot be listed or holds a
/// symbolic link or a folder whose name a rule would read as a pattern:
/// a silent skip would leave the files open.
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
        return Ok(Checkout::Plain {
            admin_folders: admin_folders(&dot_git, None)?,
        });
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
            let head = std::fs::symlink_metadata(admin.join("HEAD"));
            if !head.is_ok_and(|meta| meta.is_file()) {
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
    let admin_folders = admin_folders(&common, Some(&admin))?;
    Ok(Checkout::Linked {
        admin,
        common,
        admin_folders,
    })
}

/// Fails, naming `path`, when `text`, its path or name as the install
/// writes it, holds a character a rule would read as a pattern, or a
/// control character.
fn literal(path: &Path, text: &str) -> Result<(), CheckoutError> {
    if text.contains(PATTERN_CHARS) || text.chars().any(char::is_control) {
        return Err(unprotected(
            path,
            "holds a character a permission rule or a sandbox path would read \
             as a pattern",
        ));
    }
    Ok(())
}

/// The name of each folder under `git_dir`'s `worktrees` but `own`, in
/// order, or none when there is no `worktrees`. Other entries that are not
/// folders are left out, since git keeps none there.
fn admin_folders(git_dir: &Path, own: Option<&Path>) -> Result<Vec<String>, CheckoutError> {
    let worktrees = git_dir.join(WORKTREES);
    let unlisted =
        |err: std::io::Error| unprotected(&worktrees, &format!("could not be listed ({err})"));
    let entries = match std::fs::read_dir(&worktrees) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(unlisted(err)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(unlisted)?;
        let path = entry.path();
        if own == Some(path.as_path()) {
            continue;
        }
        let kind = entry
            .file_type()
            .map_err(|err| unprotected(&path, &format!("could not be looked at ({err})")))?;
        if kind.is_symlink() {
            return Err(unprotected(&path, "is a symbolic link"));
        }
        if !kind.is_dir() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| unprotected(&path, "has a name that is not UTF-8"))?;
        literal(&path, &name)?;
        names.push(name);
    }
    names.sort();
    Ok(names)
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
/// `.git` file, then its own [`ADMIN_FILES`], then the paths of the common
/// git dir by absolute path. When the admin folder is the common git dir,
/// only its admin files that are not among the [`GIT_DIR_FILES`] are
/// added before them, so none is named twice.
fn git_paths(checkout: &Checkout) -> Vec<(String, bool)> {
    let mut paths = Vec::new();
    match checkout {
        Checkout::NoRepository => git_dir_paths(&mut paths, "./.git", &[]),
        Checkout::Plain { admin_folders } => git_dir_paths(&mut paths, "./.git", admin_folders),
        Checkout::Linked {
            admin,
            common,
            admin_folders,
        } => {
            paths.push(("./.git".to_owned(), false));
            let own = ADMIN_FILES
                .iter()
                .filter(|file| admin != common || !GIT_DIR_FILES.contains(file));
            let admin = admin.to_string_lossy();
            paths.extend(own.map(|file| (format!("{admin}/{file}"), false)));
            git_dir_paths(&mut paths, &common.to_string_lossy(), admin_folders);
        }
    }
    paths
}

/// Adds the paths of a repository's own git folder, `git_dir`, to `paths`:
/// its [`GIT_DIR_FILES`]; the [`ADMIN_FILES`] of every admin folder under
/// it, by a pattern that matches any one folder name, then of each of
/// `admin_folders` by name; then the [`GIT_DIR_FILES`] of every submodule's
/// git folder under it, by a pattern.
fn git_dir_paths(paths: &mut Vec<(String, bool)>, git_dir: &str, admin_folders: &[String]) {
    let own_files = |folder: String| {
        GIT_DIR_FILES
            .iter()
            .map(move |file| (format!("{folder}/{file}"), *file == "hooks"))
    };
    paths.extend(own_files(git_dir.to_owned()));
    for folder in std::iter::once("*").chain(admin_folders.iter().map(String::as_str)) {
        paths.extend(
            ADMIN_FILES
                .iter()
                .map(|file| (format!("{git_dir}/{WORKTREES}/{folder}/{file}"), false)),
        );
    }
    paths.extend(own_files(format!("{git_dir}/{MODULES}/*")));
}

/// The sandbox paths a sandboxed command may not write: the files the
/// install protects, relative to the worktree (a leading `./` anchors a
/// sandbox path in the local settings at the session's working folder);
/// then the checkout's git files (a leading `/` is the root of the disk
/// in a sandbox path, a folder covers all it holds, and a `*` matches any
/// one folder name).
pub fn deny_write(checkout: &Checkout) -> impl Iterator<Item = String> {
    crate::install::PROTECTED
        .iter()
        .map(|path| format!("./{path}"))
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
/// file tools off every session's env file.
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
        .chain(std::iter::once(format!("Edit({SESSION_ENV}/**)")))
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
                        "~/.claude.json", "~/.claude/settings.json"
                    ],
                    "allowWrite": ["~/.cargo/advisory-dbs", "~/.cargo/registry", "~/.cargo/git"],
                    "denyWrite": [
                        "./.claude/settings.local.json",
                        "./.claude/ostinato-session",
                        "./.claude/settings.json",
                        // No repository yet: the entries a plain checkout
                        // gets, so a git init here is covered.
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
                        "./.git/modules/*/commondir"
                    ]
                },
                "network": {
                    "allowedDomains": [
                        "github.com", "api.github.com", "crates.io", "index.crates.io",
                        "static.crates.io"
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
                "allowedDomains": ["dl.google.com", "github.com"],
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
        assert_eq!(rules.len(), CREDENTIALS.len() + folders + 1);
        // The file tools may not change any session's env file, which
        // holds the token and runs before each command.
        assert_eq!(rules.last().unwrap(), "Edit(~/.claude/session-env/**)");
        // Grep and Glob rules are accepted but never match, so none is
        // written.
        assert!(
            rules[..rules.len() - 1]
                .iter()
                .all(|rule| rule.starts_with("Read(~/"))
        );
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
                // Its own admin folder is not among the others.
                admin_folders: vec!["other".to_owned()],
            }
        );
        let mut settings = j(json!({}));
        add_sandbox(&mut settings, &found).unwrap();
        add_sandbox(&mut settings, &found).unwrap();
        let admin_text = admin.to_string_lossy();
        let common_text = common.to_string_lossy();
        assert_eq!(
            deny_write_of(&settings),
            [
                "./.claude/settings.local.json".to_owned(),
                "./.claude/ostinato-session".to_owned(),
                "./.claude/settings.json".to_owned(),
                "./.git".to_owned(),
                format!("{admin_text}/commondir"),
                format!("{admin_text}/gitdir"),
                format!("{admin_text}/config.worktree"),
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
                // Every submodule's git files, by pattern.
                format!("{common_text}/modules/*/config"),
                format!("{common_text}/modules/*/config.worktree"),
                format!("{common_text}/modules/*/hooks"),
                format!("{common_text}/modules/*/commondir"),
            ]
        );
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

    #[test]
    fn a_plain_checkout_and_a_folder_with_no_repository_deny_the_same_git_files() {
        let dir = scratch("plain");
        assert_eq!(checkout(&dir).unwrap(), Checkout::NoRepository);
        let mut none = j(json!({}));
        add_sandbox(&mut none, &Checkout::NoRepository).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let found = checkout(&dir).unwrap();
        assert_eq!(
            found,
            Checkout::Plain {
                admin_folders: Vec::new()
            }
        );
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
            Checkout::Plain {
                admin_folders: vec!["a".to_owned(), "b".to_owned()]
            }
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
            ]
        );
        // A folder name a rule would read as a pattern fails, naming it.
        let odd = worktrees.join("odd*");
        std::fs::create_dir_all(&odd).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, odd);
        assert!(err.why.contains("pattern"), "{err}");
        std::fs::remove_dir_all(&odd).unwrap();
        // So does a symbolic link, which git never puts there.
        let link = worktrees.join("link");
        std::os::unix::fs::symlink(worktrees.join("a"), &link).unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, link);
        assert!(err.why.starts_with("is a symbolic link"), "{err}");
        std::fs::remove_file(&link).unwrap();
        // A worktrees that cannot be listed fails, naming it.
        std::fs::remove_dir_all(&worktrees).unwrap();
        std::fs::write(&worktrees, "").unwrap();
        let err = checkout(&dir).unwrap_err();
        assert_eq!(err.path, worktrees);
        assert!(err.why.starts_with("could not be listed ("), "{err}");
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
                admin_folders: Vec::new(),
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
}
