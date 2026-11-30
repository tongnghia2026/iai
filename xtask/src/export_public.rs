//! `export-public`: the public tree, what is committed at HEAD less the
//! working notes.
//!
//! ```text
//! cargo xtask export-public <out-dir>
//! cargo xtask export-public --sync <clone of the public repository>
//! ```
//!
//! The whole program is published; only the paths in [`PRIVATE`] stay here.
//! What is under `.github/public/` is the public repository's own `.github/`.
//!
//! Only committed files are read (the blobs of HEAD): nothing untracked or
//! ignored can end up in the output. The output folder must be outside this
//! repository; without `--sync` it must be new or empty. With `--sync` it is a
//! clone of the public repository, whose files are replaced by the tree (its
//! `.git` is left alone): commit and push there afterwards. Nothing is pushed
//! or published here.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Paths (a trailing slash means the whole folder) that stay private.
const PRIVATE: &[&str] = &[
    // Working notes: the plans, what customers' files were tried on.
    "docs/planning/",
    "AGENTS.md",
    // What is left of models that nothing loads any more, and how the author
    // converted them; the models in use are in docs/AI_MODELS.md.
    "models/bisenet/",
    "models/body-parsing/",
    "models/iat/",
    "models/nafnet/",
    "models/retouch-manifest.json",
    "scripts/export_retouch_onnx.py",
    // The private repository's own workflows: releases are built there only.
    ".github/workflows/",
];

/// What no published file may hold, whatever its path: the marks of a secret
/// (the author's own signing key file, a private key, a token).
const SECRETS: &[&str] = &[
    "-----BEGIN PRIVATE KEY",
    "-----BEGIN OPENSSH PRIVATE",
    "-----BEGIN RSA PRIVATE",
    "github_pat_1",
    "ghp_0",
    "khóa bí mật để cấp mã",
];

/// Folders whose files are published under another path.
const OVERLAY: &[(&str, &str)] = &[(".github/public/", ".github/")];

pub fn run(args: Vec<String>) -> Result<(), String> {
    let (sync, out) = match args.as_slice() {
        [flag, out] if flag == "--sync" => (true, out),
        [out] if out != "--sync" => (false, out),
        _ => {
            return Err(
                "usage: cargo xtask export-public [--sync] <folder outside the repository>"
                    .to_owned(),
            );
        }
    };
    let root = super::workspace_root()?;
    let out = std::path::absolute(out).map_err(|e| format!("{out}: {e}"))?;
    if inside(&out, &root) {
        return Err("the output folder must be outside the repository".to_owned());
    }
    if sync {
        if !out.join(".git").is_dir() {
            return Err(format!(
                "--sync wants a clone of the public repository: {}",
                out.display()
            ));
        }
    } else if std::fs::read_dir(&out).is_ok_and(|mut d| d.next().is_some()) {
        return Err(format!(
            "the output folder must be new or empty: {}",
            out.display()
        ));
    }
    if !worktree_clean(&root)? {
        return Err("commit or stash first: the export is of HEAD".to_owned());
    }

    let files = head_files(&root)?;
    for path in PRIVATE.iter().chain(OVERLAY.iter().map(|(src, _)| src)) {
        if !files.keys().any(|f| is_under(f, &[path])) {
            return Err(format!("names nothing that is tracked: {path}"));
        }
    }

    let mut kept: BTreeMap<String, File> = BTreeMap::new();
    for (path, file) in &files {
        if let Some((src, dst)) = OVERLAY.iter().find(|(src, _)| path.starts_with(src)) {
            kept.insert(format!("{dst}{}", &path[src.len()..]), file.clone());
        } else if !is_under(path, PRIVATE) {
            kept.entry(path.clone()).or_insert_with(|| file.clone());
        }
    }
    for (path, file) in &kept {
        if let Some(mark) = secret_in(path, &file.data) {
            return Err(format!("{path} would publish a secret: {mark}"));
        }
    }

    if sync {
        for entry in std::fs::read_dir(&out).map_err(|e| format!("{}: {e}", out.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            let gone = if path.is_dir() && !path.is_symlink() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            gone.map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    for (path, file) in &kept {
        let dest = path.split('/').fold(out.clone(), |p, part| p.join(part));
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&dest, &file.data).map_err(|e| format!("{}: {e}", dest.display()))?;
        #[cfg(unix)]
        if file.executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("{}: {e}", dest.display()))?;
        }
    }
    settle_lock(&out)?;

    let head = git(&root, &["rev-parse", "--short", "HEAD"])?;
    let left: Vec<&String> = files
        .keys()
        .filter(|f| !OVERLAY.iter().any(|(src, _)| is_under(f, &[src])) && !kept.contains_key(*f))
        .collect();
    println!(
        "public tree of {} written to {}",
        String::from_utf8_lossy(&head).trim(),
        out.display()
    );
    println!("  {} files kept, {} left out:", kept.len(), left.len());
    for prefix in PRIVATE {
        let n = left.iter().filter(|f| is_under(f, &[prefix])).count();
        println!("    {n:4}  {prefix}");
    }
    Ok(())
}

#[derive(Clone)]
struct File {
    data: Vec<u8>,
    #[cfg_attr(not(unix), allow(dead_code))]
    executable: bool,
}

/// `git args` in `root`, files read as stored: no line endings turned.
fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    run_git(root, &["-c", "core.autocrlf=false"], args)
}

/// Whether nothing is changed or new in the checkout at `root`. Asked as
/// the checkout is set up: one whose line endings were turned on the way
/// out (Windows, `core.autocrlf`) is no change, and with the setting
/// forced off git would call every text file changed.
fn worktree_clean(root: &Path) -> Result<bool, String> {
    Ok(run_git(root, &[], &["status", "--porcelain"])?
        .trim_ascii()
        .is_empty())
}

fn run_git(root: &Path, config: &[&str], args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .args(config)
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

/// Every regular file committed at HEAD, by path, as stored.
fn head_files(root: &Path) -> Result<BTreeMap<String, File>, String> {
    let listing = git(root, &["ls-tree", "-r", "-z", "HEAD"])?;
    // `<mode> blob <sha>\t<path>`; links and submodules are left out, as an
    // archive's regular files would leave them.
    let mut entries = Vec::new();
    for entry in listing.split(|&b| b == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let (meta, path) = entry
            .split_once('\t')
            .ok_or_else(|| format!("git ls-tree: {entry}"))?;
        let mut meta = meta.split(' ');
        let (Some(mode), Some(kind), Some(sha)) = (meta.next(), meta.next(), meta.next()) else {
            return Err(format!("git ls-tree: {entry}"));
        };
        if kind == "blob" && (mode == "100644" || mode == "100755") {
            entries.push((path.to_owned(), sha.to_owned(), mode == "100755"));
        }
    }

    let mut cat = Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git cat-file: {e}"))?;
    let mut stdin = cat.stdin.take().ok_or("git cat-file: no stdin")?;
    let shas: Vec<String> = entries.iter().map(|(_, sha, _)| sha.clone()).collect();
    let writer = std::thread::spawn(move || -> std::io::Result<()> {
        for sha in shas {
            writeln!(stdin, "{sha}")?;
        }
        Ok(())
    });
    let mut reader = BufReader::new(cat.stdout.take().ok_or("git cat-file: no stdout")?);
    let mut files = BTreeMap::new();
    for (path, sha, executable) in entries {
        let mut header = String::new();
        reader
            .read_line(&mut header)
            .map_err(|e| format!("git cat-file: {e}"))?;
        // `<sha> blob <size>`
        let size: usize = header
            .trim_end()
            .rsplit(' ')
            .next()
            .and_then(|s| s.parse().ok())
            .filter(|_| header.starts_with(&sha))
            .ok_or_else(|| format!("git cat-file: {path}: {}", header.trim_end()))?;
        let mut data = vec![0; size];
        reader
            .read_exact(&mut data)
            .map_err(|e| format!("git cat-file: {path}: {e}"))?;
        let mut newline = [0u8; 1];
        reader
            .read_exact(&mut newline)
            .map_err(|e| format!("git cat-file: {e}"))?;
        files.insert(path, File { data, executable });
    }
    writer
        .join()
        .map_err(|_| "git cat-file: the writer stopped".to_owned())?
        .map_err(|e| format!("git cat-file: {e}"))?;
    cat.wait().map_err(|e| format!("git cat-file: {e}"))?;
    Ok(files)
}

/// The mark of a secret `data` holds; this file may name them.
fn secret_in(path: &str, data: &[u8]) -> Option<&'static str> {
    if path == "xtask/src/export_public.rs" {
        return None;
    }
    SECRETS
        .iter()
        .find(|mark| {
            data.windows(mark.len())
                .any(|bytes| bytes == mark.as_bytes())
        })
        .copied()
}

/// `path` is one of `prefixes`, or inside one ending in `/`.
fn is_under(path: &str, prefixes: &[&str]) -> bool {
    prefixes
        .iter()
        .any(|p| path == *p || (p.ends_with('/') && path.starts_with(p)))
}

/// `out` is `root` or inside it (letter case aside, as on Windows).
fn inside(out: &Path, root: &Path) -> bool {
    let parts = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let (out, root) = (parts(out), parts(root));
    out.len() >= root.len() && out.iter().zip(&root).all(|(a, b)| a == b)
}

/// The public tree's lock file is in line with its manifests: cargo reads
/// them as any build would. Offline first, from what this machine has
/// downloaded.
fn settle_lock(out: &Path) -> Result<(), String> {
    for offline in [true, false] {
        let mut cargo = super::cargo();
        cargo
            .current_dir(out)
            .args(["metadata", "--format-version", "1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if offline {
            cargo.arg("--offline");
        }
        if cargo.status().map_err(|e| format!("cargo: {e}"))?.success() {
            return Ok(());
        }
    }
    Err(format!(
        "cargo metadata in {} failed: the public tree does not resolve",
        out.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 27/10: on the release builder (Windows, `core.autocrlf` on) every
    /// file was checked out with CRLF; asked with the setting forced off,
    /// git called all 649 of them changed and the export would not run.
    #[test]
    fn a_checkout_with_its_line_endings_turned_is_clean() -> Result<(), String> {
        let dir = std::env::temp_dir().join(format!("xtask-crlf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let run = |args: &[&str]| -> Result<(), String> {
            let ok = Command::new("git")
                .args(["-c", "user.name=x", "-c", "user.email=x@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&dir)
                .output()
                .map_err(|e| e.to_string())?
                .status
                .success();
            if ok {
                Ok(())
            } else {
                Err(format!("git {}", args.join(" ")))
            }
        };
        let file = dir.join("a.txt");
        let write = |text: &str| std::fs::write(&file, text).map_err(|e| e.to_string());
        run(&["init", "-q"])?;
        write("one\ntwo\n")?;
        run(&["add", "a.txt"])?;
        run(&["commit", "-q", "-m", "a"])?;
        // Checked out again as a Windows clone writes it.
        run(&["config", "core.autocrlf", "true"])?;
        std::fs::remove_file(&file).map_err(|e| e.to_string())?;
        run(&["checkout", "--", "a.txt"])?;
        let crlf = std::fs::read(&file).map_err(|e| e.to_string())?;
        assert_eq!(crlf, b"one\r\ntwo\r\n");
        assert!(worktree_clean(&dir)?);
        write("one\r\nthree\r\n")?;
        assert!(!worktree_clean(&dir)?);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn the_working_notes_and_secrets_stay() {
        assert!(is_under("docs/planning/x.md", PRIVATE));
        assert!(is_under("AGENTS.md", PRIVATE));
        assert!(!is_under("docs/planning.md", PRIVATE));
        assert!(!is_under("crates/iai-pro/src/lib.rs", PRIVATE));
        assert!(secret_in("a.txt", b"x\n-----BEGIN PRIVATE KEY-----\n").is_some());
        assert!(secret_in("a.txt", b"nothing here").is_none());
    }

    #[test]
    fn the_output_may_not_be_inside_the_repository() {
        let root = Path::new("/Users/A/IAI");
        assert!(inside(Path::new("/users/a/iai/out"), root));
        assert!(!inside(Path::new("/Users/A/IAI-public"), root));
    }
}
