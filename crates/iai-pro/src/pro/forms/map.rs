//! The map of a template: what each of its blanks is to be filled with,
//! guessed when it is learnt and put right by the person, kept as JSON
//! under the file's SHA-256. A template that changes (the state issues a
//! new one, copied over the old) is learnt again, and every blank whose
//! label the old map knew keeps the answer it had.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::FormError;
use super::blanks::{Slot, SlotKind};
use super::fields;

/// What changes when the map's layout does.
pub const VERSION: u32 = 1;

/// One blank of a template and what fills it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MapBlank {
    /// Its number, from 1, in the order of the template.
    pub n: usize,
    /// What it is known by from one version of the template to the next:
    /// its label, folded, and how many blanks before it have the same.
    pub key: String,
    pub kind: SlotKind,
    /// The words printed before it.
    pub label: String,
    /// Its line, every blank of it shown by its number.
    pub context: String,
    /// The field it is filled with (`fields::FIELDS`), "" when not known,
    /// `bo_trong` to leave it blank.
    pub field: String,
    /// Whose field: a role (`fields::ROLES`), "" for one of the paper.
    pub role: String,
    /// A table of people: the field of each column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    /// Put right (or confirmed) by the person: not a guess.
    #[serde(default)]
    pub checked: bool,
    /// Taken from the map of the template before it changed.
    #[serde(default)]
    pub kept: bool,
}

impl MapBlank {
    /// Whether the app knows what fills it.
    pub fn known(&self) -> bool {
        !self.field.is_empty()
    }
}

/// A template's map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormMap {
    pub version: u32,
    /// The template's SHA-256, in hex.
    pub sha256: String,
    /// Its file name when learnt.
    pub file_name: String,
    /// Its title («HỢP ĐỒNG THUÊ PHÒNG TRỌ»).
    pub title: String,
    /// When it was saved, in seconds since 1970.
    pub saved: u64,
    pub blanks: Vec<MapBlank>,
}

impl FormMap {
    /// The map the blanks found give, as guessed.
    pub fn guessed(slots: &[Slot], sha256: &str, file_name: &str, title: &str) -> FormMap {
        let blanks = slots
            .iter()
            .enumerate()
            .map(|(i, s)| MapBlank {
                n: i + 1,
                key: s.key.clone(),
                kind: s.kind,
                label: s.label.clone(),
                context: s.context.clone(),
                field: s.field.to_string(),
                role: s.role.to_string(),
                columns: s
                    .table
                    .as_ref()
                    .map(|t| t.columns.iter().map(|c| c.to_string()).collect())
                    .unwrap_or_default(),
                checked: false,
                kept: false,
            })
            .collect();
        FormMap {
            version: VERSION,
            sha256: sha256.to_string(),
            file_name: file_name.to_string(),
            title: title.to_string(),
            saved: now(),
            blanks,
        }
    }

    /// Blank `n`.
    pub fn blank(&self, n: usize) -> Option<&MapBlank> {
        self.blanks.iter().find(|b| b.n == n)
    }

    /// How many blanks the app knows what to fill with.
    pub fn known(&self) -> usize {
        self.blanks.iter().filter(|b| b.known()).count()
    }

    /// The answers of `old` (a map of an earlier version of the same
    /// template) for every blank whose key it has; the numbers of the
    /// blanks it did not have.
    pub fn keep_from(&mut self, old: &FormMap) -> (usize, Vec<usize>) {
        let mut kept = 0;
        let mut new = Vec::new();
        for b in &mut self.blanks {
            match old
                .blanks
                .iter()
                .find(|o| o.key == b.key && o.kind == b.kind)
            {
                Some(o) => {
                    b.field = o.field.clone();
                    b.role = o.role.clone();
                    if !o.columns.is_empty() && o.columns.len() == b.columns.len() {
                        b.columns = o.columns.clone();
                    }
                    b.checked = o.checked;
                    b.kept = true;
                    kept += 1;
                }
                None => new.push(b.n),
            }
        }
        (kept, new)
    }

    /// The person's answers.
    pub fn correct(&mut self, corrections: &[Correction]) -> Result<(), FormError> {
        for c in corrections {
            let Some(b) = self.blanks.iter_mut().find(|b| b.n == c.n) else {
                return Err(FormError::new(
                    format!("no blank {} in this template", c.n),
                    format!("Mẫu này không có chỗ trống số {}", c.n),
                ));
            };
            if !c.field.is_empty() && fields::field(&c.field).is_none() && c.field != "danh_sach" {
                return Err(FormError::new(
                    format!("no field «{}»", c.field),
                    format!("Không có thông tin tên «{}»", c.field),
                ));
            }
            if let Some(role) = &c.role
                && !role.is_empty()
                && fields::role(role).is_none()
            {
                return Err(FormError::new(
                    format!("no role «{role}»"),
                    format!("Không có vai «{role}»"),
                ));
            }
            b.field = c.field.clone();
            if let Some(role) = &c.role {
                b.role = role.clone();
            }
            if let Some(columns) = &c.columns {
                b.columns = columns.clone();
            }
            b.checked = true;
        }
        Ok(())
    }
}

/// The person's answer for one blank.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Correction {
    /// The blank's number.
    #[schemars(range(min = 1, max = 10000))]
    pub n: usize,
    /// The field to fill it with (`bo_trong`: leave it blank; "": not known).
    #[schemars(length(max = 64))]
    pub field: String,
    /// Whose field it is.
    #[schemars(length(max = 64))]
    pub role: Option<String>,
    /// A table of people: the field of each column.
    pub columns: Option<Vec<String>>,
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Where the maps are kept when the caller names no folder.
pub fn default_dir() -> PathBuf {
    iai_platform::app_data::dir().join("forms")
}

/// The file of the map of the template whose SHA-256 is `sha256`.
pub fn path(dir: &Path, sha256: &str) -> PathBuf {
    dir.join(format!("{sha256}.json"))
}

/// The map saved for the template whose SHA-256 is `sha256`.
pub fn load(dir: &Path, sha256: &str) -> Option<FormMap> {
    let text = std::fs::read_to_string(path(dir, sha256)).ok()?;
    let map: FormMap = serde_json::from_str(&text).ok()?;
    (map.version == VERSION && map.sha256 == sha256).then_some(map)
}

/// The latest map of an earlier version of a template: one of another
/// SHA-256 learnt from a file of the same name, or with the same title.
pub fn earlier(dir: &Path, sha256: &str, file_name: &str, title: &str) -> Option<FormMap> {
    let read = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(u8, FormMap)> = None;
    for entry in read.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(map) = std::fs::read_to_string(&p)
            .ok()
            .and_then(|t| serde_json::from_str::<FormMap>(&t).ok())
        else {
            continue;
        };
        if map.sha256 == sha256 || map.version != VERSION {
            continue;
        }
        let same_name = map.file_name.eq_ignore_ascii_case(file_name);
        let same_title = !title.is_empty() && map.title == title;
        let rank = match (same_name, same_title) {
            (true, true) => 2,
            (true, false) | (false, true) => 1,
            _ => continue,
        };
        let better = best
            .as_ref()
            .is_none_or(|(r, m)| rank > *r || (rank == *r && map.saved > m.saved));
        if better {
            best = Some((rank, map));
        }
    }
    best.map(|(_, m)| m)
}

/// `map` saved in `dir`; where.
pub fn save(dir: &Path, map: &FormMap) -> Result<PathBuf, FormError> {
    let io = |e: std::io::Error| {
        FormError::new(
            format!("saving the map in {}: {e}", dir.display()),
            format!("Không lưu được bản đồ mẫu vào {}", dir.display()),
        )
    };
    std::fs::create_dir_all(dir).map_err(io)?;
    let file = path(dir, &map.sha256);
    let text = serde_json::to_string_pretty(map)
        .map_err(|e| FormError::new(e.to_string(), "Không ghi được bản đồ mẫu"))?;
    // Written beside, then moved over: a crash leaves the old map whole.
    let part = file.with_extension("json.part");
    std::fs::write(&part, text).map_err(io)?;
    std::fs::rename(&part, &file).map_err(io)?;
    Ok(file)
}
