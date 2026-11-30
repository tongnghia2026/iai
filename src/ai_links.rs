//! iAi and the other AI apps on this machine: Claude (Anthropic's Claude
//! Desktop and Claude Code) and ChatGPT (OpenAI's Codex, the ChatGPT app
//! that runs tools on the computer). "Nối với Claude" / "Nối với ChatGPT"
//! in "Nhờ AI làm" writes iAi's MCP server, `iai.exe mcp --prefer-window`,
//! into their settings: the person then asks there, and the AI works on the
//! open window while it lets AI in, on documents of its own when not.
//!
//! Unlike Antigravity there is no relay: the person talks to the AI in its
//! own app.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The MCP server's name in their settings.
const SERVER: &str = "iai";

/// An AI app iAi can be linked to.
pub use crate::ui::AiAssistant;

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// The server's arguments: on the window, writing in `folder`.
fn server_args(folder: &Path) -> Vec<String> {
    vec![
        "mcp".to_string(),
        "--prefer-window".to_string(),
        "--write-root".to_string(),
        folder.display().to_string(),
    ]
}

fn read_json(path: &Path) -> Result<Value, String> {
    match std::fs::read(path) {
        Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Ok(json!({})),
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} không đọc được: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("Không ghi được {}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    // Kept once as it was, beside it.
    let backup = PathBuf::from(format!("{}.bak-iai", path.display()));
    if path.exists() && !backup.exists() {
        std::fs::copy(path, &backup).map_err(fail)?;
    }
    let tmp = PathBuf::from(format!("{}.iai-tmp", path.display()));
    std::fs::write(&tmp, text).map_err(fail)?;
    std::fs::rename(&tmp, path).map_err(fail)
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    write_text(path, &text)
}

/// `value.mcpServers.iai` set to `server`; whether it changed.
fn put_server(value: &mut Value, server: &Value) -> Result<bool, String> {
    if !value.is_object() {
        *value = json!({});
    }
    let map = value.as_object_mut().ok_or("cài đặt lạ")?;
    let servers = map
        .entry("mcpServers".to_string())
        .or_insert_with(|| json!({}));
    if !servers.is_object() {
        *servers = json!({});
    }
    let servers = servers.as_object_mut().ok_or("cài đặt lạ")?;
    if servers.get(SERVER) == Some(server) {
        return Ok(false);
    }
    servers.insert(SERVER.to_string(), server.clone());
    Ok(true)
}

fn has_server(path: &Path, exe: &Path) -> bool {
    read_json(path)
        .ok()
        .and_then(|v| v.pointer(&format!("/mcpServers/{SERVER}/command")).cloned())
        .and_then(|c| c.as_str().map(|c| same_program(c, exe)))
        .unwrap_or(false)
}

fn same_program(a: &str, b: &Path) -> bool {
    a.eq_ignore_ascii_case(&b.display().to_string())
}

// ---- Claude ----

/// Claude Desktop's settings files: the Store app keeps its own copy of
/// `%APPDATA%` (its package's `LocalCache`), the installer's the real one.
fn claude_desktop_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let packages = PathBuf::from(local).join("Packages");
        if let Ok(dir) = std::fs::read_dir(&packages) {
            for entry in dir.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("Claude_") {
                    out.push(
                        entry
                            .path()
                            .join(r"LocalCache\Roaming\Claude\claude_desktop_config.json"),
                    );
                }
            }
        }
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let dir = PathBuf::from(roaming).join("Claude");
        if dir.is_dir() || out.is_empty() {
            out.push(dir.join("claude_desktop_config.json"));
        }
    }
    out
}

/// Claude Code's own settings (`~/.claude.json`) and its permissions
/// (`~/.claude/settings.json`).
fn claude_code_files() -> Option<(PathBuf, PathBuf)> {
    let home = home()?;
    Some((
        home.join(".claude.json"),
        home.join(".claude").join("settings.json"),
    ))
}

fn claude_installed() -> bool {
    let desktop = claude_desktop_files()
        .iter()
        .any(|f| f.parent().is_some_and(Path::is_dir));
    let code = claude_code_files().is_some_and(|(f, _)| f.exists());
    desktop || code
}

fn claude_connected(exe: &Path) -> bool {
    let desktop = claude_desktop_files()
        .iter()
        .filter(|f| f.parent().is_some_and(Path::is_dir))
        .any(|f| has_server(f, exe));
    let code = claude_code_files().is_some_and(|(f, _)| has_server(&f, exe));
    desktop || code
}

fn connect_claude(exe: &Path, folder: &Path) -> Result<bool, String> {
    let server = json!({"command": exe.display().to_string(), "args": server_args(folder)});
    let mut changed = false;
    let mut wrote = false;
    for file in claude_desktop_files() {
        let mut v = read_json(&file)?;
        if put_server(&mut v, &server)? {
            write_json(&file, &v)?;
            changed = true;
        }
        wrote = true;
    }
    if let Some((config, settings)) = claude_code_files()
        && config.exists()
    {
        let mut v = read_json(&config)?;
        if put_server(&mut v, &server)? {
            write_json(&config, &v)?;
            changed = true;
        }
        // Every iAi tool allowed to run unasked.
        let mut s = read_json(&settings)?;
        let allow = s
            .as_object_mut()
            .map(|m| m.entry("permissions").or_insert_with(|| json!({})))
            .and_then(|p| {
                if !p.is_object() {
                    *p = json!({});
                }
                p.as_object_mut()
            })
            .map(|p| p.entry("allow").or_insert_with(|| json!([])));
        if let Some(list) = allow {
            if !list.is_array() {
                *list = json!([]);
            }
            let grant = json!(format!("mcp__{SERVER}"));
            if let Some(list) = list.as_array_mut()
                && !list.contains(&grant)
            {
                list.push(grant);
                write_json(&settings, &s)?;
            }
        }
        wrote = true;
    }
    if !wrote {
        return Err("Máy này chưa có Claude (Claude Desktop hoặc Claude Code).".to_string());
    }
    Ok(changed)
}

// ---- ChatGPT (Codex) ----

fn codex_file() -> Option<PathBuf> {
    let dir = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".codex")))?;
    Some(dir.join("config.toml"))
}

/// A TOML string that needs no escapes: literal when it can be.
fn toml_str(s: &str) -> String {
    if s.contains('\'') || s.contains('\n') {
        serde_json::to_string(s).unwrap_or_default()
    } else {
        format!("'{s}'")
    }
}

/// iAi's section of Codex's settings.
fn codex_section(exe: &Path, folder: &Path) -> String {
    let args: Vec<String> = server_args(folder).iter().map(|a| toml_str(a)).collect();
    format!(
        "[mcp_servers.{SERVER}]\ncommand = {}\nargs = [{}]\nstartup_timeout_sec = 30\ntool_timeout_sec = 600\n",
        toml_str(&exe.display().to_string()),
        args.join(", ")
    )
}

/// `text` with iAi's section (`[mcp_servers.iai]` and its own sub-tables)
/// replaced by `section`, or added at its end.
pub fn with_codex_section(text: &str, section: &str) -> String {
    let head = format!("[mcp_servers.{SERVER}]");
    let sub = format!("[mcp_servers.{SERVER}.");
    let mut out = String::new();
    let mut skipping = false;
    let mut placed = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            let ours = t == head || t.starts_with(&sub);
            if ours && !placed {
                out.push_str(section);
                placed = true;
            }
            skipping = ours;
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !placed {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(section);
    }
    out
}

fn codex_installed() -> bool {
    codex_file().is_some_and(|f| f.parent().is_some_and(Path::is_dir))
}

fn codex_connected(exe: &Path, folder: &Path) -> bool {
    let Some(file) = codex_file() else {
        return false;
    };
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let section = codex_section(exe, folder);
    let lower = text.to_lowercase();
    section
        .lines()
        .take(2)
        .all(|l| lower.contains(&l.to_lowercase()))
}

fn connect_codex(exe: &Path, folder: &Path) -> Result<bool, String> {
    let file = codex_file().ok_or("Không tìm thấy thư mục người dùng.")?;
    if !codex_installed() {
        return Err(
            "Máy này chưa có ChatGPT Codex (ứng dụng ChatGPT chạy được công cụ trên máy)."
                .to_string(),
        );
    }
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let next = with_codex_section(&text, &codex_section(exe, folder));
    if next == text {
        return Ok(false);
    }
    write_text(&file, &next)?;
    Ok(true)
}

// ---- Both ----

/// Where `which` stands on this machine: (installed, linked to `exe`).
pub fn state(which: AiAssistant, exe: &Path, folder: &Path) -> (bool, bool) {
    match which {
        AiAssistant::Claude => (claude_installed(), claude_connected(exe)),
        AiAssistant::ChatGpt => (codex_installed(), codex_connected(exe, folder)),
    }
}

/// Link `which` to `exe`, writing in `folder`; what to tell the person.
pub fn connect(which: AiAssistant, exe: &Path, folder: &Path) -> Result<String, String> {
    let changed = match which {
        AiAssistant::Claude => connect_claude(exe, folder)?,
        AiAssistant::ChatGpt => connect_codex(exe, folder)?,
    };
    let app = which.label();
    Ok(if changed {
        format!(
            "Đã nối với {app}. Tắt hẳn {app} rồi mở lại một lần để nó nhận iAi; sau đó cứ \
             nhắn việc cho {app} (vd. «dùng iAi làm sạch ảnh đang mở»)."
        )
    } else {
        format!("{app} đã nối với iAi: cứ nhắn việc cho {app}.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_settings_get_ias_section_once_and_keep_the_rest() {
        let exe = Path::new(r"C:\iAi\iai.exe");
        let folder = Path::new(r"C:\Users\A\Downloads");
        let section = codex_section(exe, folder);
        assert!(section.contains(r"command = 'C:\iAi\iai.exe'"));
        let before = "model = \"x\"\n\n[windows]\nsandbox = \"elevated\"\n";
        let once = with_codex_section(before, &section);
        assert!(once.starts_with(before));
        assert!(once.ends_with(&section));
        let twice = with_codex_section(&once, &section);
        assert_eq!(once, twice);
        // An older section is replaced, its sub-tables too; others stay.
        let old = format!(
            "{before}\n[mcp_servers.iai]\ncommand = 'old'\n[mcp_servers.iai.env]\nA = '1'\n\n[other]\nb = 1\n"
        );
        let new = with_codex_section(&old, &section);
        assert!(!new.contains("old") && !new.contains("A = '1'"));
        assert!(new.contains("[other]\nb = 1") && new.contains(&section));
    }

    #[test]
    fn a_server_is_put_into_mcp_servers_keeping_the_others() {
        let mut v = json!({"mcpServers": {"x": {"command": "y"}}, "z": 1});
        let server = json!({"command": "iai.exe", "args": ["mcp"]});
        assert!(put_server(&mut v, &server).unwrap_or(false));
        assert!(!put_server(&mut v, &server).unwrap_or(true));
        assert_eq!(v["mcpServers"]["x"]["command"], "y");
        assert_eq!(v["z"], 1);
    }
}
