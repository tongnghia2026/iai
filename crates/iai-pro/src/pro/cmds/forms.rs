//! «Điền giấy tờ theo mẫu» (`forms.learn`, `forms.fill`): a Word template
//! the shop already has learnt — its blanks found and what each asks for
//! guessed, the guesses kept as a map the person puts right — then filled
//! from what is known of the customers into a new Word file beside it. The
//! template itself is never written. No AI service, no Word on the machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use iai_engine::{CmdError, Command, CommandMeta, Effect, ErrorCode, Plan, Session, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::pro::forms::{
    self, FormError, Learnt, Person, Status, Template,
    blanks::SlotKind,
    fields::{self, Kind},
    map::{Correction, FormMap, MapBlank},
    slips::Slip,
    text,
};

fn cmd_error(code: ErrorCode, e: FormError) -> CmdError {
    CmdError::new(code, e.en).vi(e.vi)
}

/// The folder of the maps: the caller's, or the app's own.
fn map_dir(dir: Option<&str>) -> PathBuf {
    dir.map(PathBuf::from)
        .unwrap_or_else(forms::map::default_dir)
}

fn open(path: &str) -> Result<Template, CmdError> {
    let p = Path::new(path);
    if !p.is_file() {
        return Err(
            CmdError::new(ErrorCode::NotFound, format!("{path}: no such file"))
                .vi(format!("Không thấy file mẫu {path}")),
        );
    }
    Template::open(p).map_err(|e| cmd_error(ErrorCode::BadParams, e))
}

// ---------------------------------------------------------------------------
// forms.learn

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LearnParams {
    /// The Word template (.docx).
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// The folder the maps are kept in (by default the app's own,
    /// `%APPDATA%\IAI\forms`).
    #[schemars(length(min = 1, max = 4096))]
    pub map_dir: Option<String>,
    /// The person's answers: what a blank the app guessed wrong is filled
    /// with. Kept in the map.
    #[serde(default)]
    #[schemars(length(max = 1000))]
    pub corrections: Vec<Correction>,
}

impl Validate for LearnParams {}

/// One blank, as the window lists it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlankOut {
    pub n: usize,
    pub kind: SlotKind,
    /// What kind of blank, in words.
    pub kind_vi: String,
    pub label: String,
    /// Its line, every blank of it shown by its number.
    pub context: String,
    /// The field it is filled with ("" when the app does not know).
    pub field: String,
    pub field_vi: String,
    /// Whose field ("" for one of the paper).
    pub role: String,
    pub role_vi: String,
    /// A table of people: the field of each column.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
    /// Put right by the person (else the app's guess).
    pub checked: bool,
    /// Kept from the earlier version of the template.
    pub kept: bool,
}

/// The fields one role is asked for: one person box of the window.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RoleNeed {
    pub role: String,
    pub role_vi: String,
    pub fields: Vec<FieldNeed>,
    /// A table: several people, one a row.
    pub many: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FieldNeed {
    pub field: String,
    pub field_vi: String,
    /// A paragraph the person types (else one line).
    pub free: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Learned {
    pub path: String,
    pub sha256: String,
    pub title: String,
    pub status: Status,
    /// One line for the status bar («Mẫu CT01 đã đổi: nhận được 18/18 chỗ
    /// trống»).
    pub message: String,
    pub blanks: Vec<BlankOut>,
    /// Blanks whose field the app knows (those to leave blank included).
    pub known: usize,
    /// Blanks whose field it does not: the person picks one.
    pub unknown: Vec<usize>,
    /// The people the form names, and what of each.
    pub roles: Vec<RoleNeed>,
    /// The paper's own values (rent, room, company…): one box of the window.
    pub values: Vec<FieldNeed>,
    /// Whether the form has a box for the ID photo.
    pub photo: bool,
    /// Blanks the earlier version of the template did not have.
    pub new_labels: Vec<usize>,
    /// Spelling slips of the template: told, never put right in the file.
    pub slips: Vec<Slip>,
    /// Where the map is saved.
    pub map_path: String,
}

fn field_vi(key: &str) -> String {
    match key {
        "" => "(chưa nhận)".into(),
        "danh_sach" => "Bảng nhiều người".into(),
        "anh" => "Ảnh thẻ".into(),
        k => fields::field(k).map_or_else(|| k.to_string(), |f| f.vi.to_string()),
    }
}

fn role_vi(key: &str) -> String {
    fields::role(key).map_or_else(|| key.to_string(), |r| r.vi.to_string())
}

fn blank_out(b: &MapBlank) -> BlankOut {
    BlankOut {
        n: b.n,
        kind: b.kind,
        kind_vi: b.kind.vi().to_string(),
        label: b.label.clone(),
        context: b.context.clone(),
        field: b.field.clone(),
        field_vi: field_vi(&b.field),
        role: b.role.clone(),
        role_vi: role_vi(&b.role),
        columns: b.columns.clone(),
        checked: b.checked,
        kept: b.kept,
    }
}

fn need(key: &str) -> FieldNeed {
    FieldNeed {
        field: key.to_string(),
        field_vi: field_vi(key),
        free: fields::field(key).is_some_and(|f| f.kind == Kind::Free),
    }
}

/// What the window asks the person for: the people by role, and the
/// paper's own values.
fn needs(map: &FormMap) -> (Vec<RoleNeed>, Vec<FieldNeed>) {
    let mut roles: Vec<RoleNeed> = Vec::new();
    let mut values: Vec<FieldNeed> = Vec::new();
    for b in &map.blanks {
        if b.kind == SlotKind::Photo {
            continue;
        }
        let person_fields: Vec<&str> = match b.kind {
            SlotKind::Table => b.columns.iter().map(String::as_str).collect(),
            SlotKind::Salutation => vec!["gioi_tinh"],
            SlotKind::Issuer => vec!["ngay_cap"],
            _ => vec![b.field.as_str()],
        };
        let kind = fields::field(&b.field).map(|f| f.kind);
        if b.kind == SlotKind::Table
            || matches!(b.kind, SlotKind::Salutation | SlotKind::Issuer)
            || kind == Some(Kind::Person)
        {
            let many = b.kind == SlotKind::Table;
            let at = match roles.iter().position(|r| r.role == b.role) {
                Some(at) => at,
                None => {
                    roles.push(RoleNeed {
                        role: b.role.clone(),
                        role_vi: role_vi(&b.role),
                        fields: Vec::new(),
                        many,
                    });
                    roles.len() - 1
                }
            };
            for f in person_fields {
                if f.is_empty() || f == "stt" {
                    continue;
                }
                if !roles[at].fields.iter().any(|x| x.field == f) {
                    roles[at].fields.push(need(f));
                }
            }
        } else if matches!(kind, Some(Kind::Job | Kind::Free))
            && !values.iter().any(|v| v.field == b.field)
        {
            values.push(need(&b.field));
        }
    }
    (roles, values)
}

fn learned(template: &Template, learnt: Learnt) -> Learned {
    let Learnt {
        map,
        status,
        kept,
        new_labels,
        slips,
        map_path,
    } = learnt;
    let name = if template.title.is_empty() {
        template.file_name()
    } else {
        template.title.clone()
    };
    let (total, known) = (map.blanks.len(), map.known());
    let message = match status {
        Status::Changed => format!(
            "Mẫu «{name}» đã đổi: nhận được {known}/{total} chỗ trống ({kept} giữ cách điền cũ, {} \
             nhãn mới)",
            new_labels.len()
        ),
        Status::Known => format!("Mẫu «{name}»: đã học, {known}/{total} chỗ trống"),
        Status::New => format!("Đã học mẫu «{name}»: nhận được {known}/{total} chỗ trống"),
    };
    let (roles, values) = needs(&map);
    Learned {
        path: template.path.display().to_string(),
        sha256: map.sha256.clone(),
        title: template.title.clone(),
        status,
        message,
        blanks: map.blanks.iter().map(blank_out).collect(),
        known,
        unknown: map
            .blanks
            .iter()
            .filter(|b| !b.known())
            .map(|b| b.n)
            .collect(),
        roles,
        values,
        photo: map.blanks.iter().any(|b| b.kind == SlotKind::Photo),
        new_labels,
        slips,
        map_path: map_path.display().to_string(),
    }
}

static LEARN: CommandMeta = CommandMeta {
    id: "forms.learn",
    label_vi: "Học mẫu giấy tờ",
    label_en: "Learn A Form Template",
    doc: "Read a Word template (.docx) the shop fills for customers (CV, job application, rental \
          contract, residence form CT01…): find its blanks (runs of dots or of a line, tabs drawn \
          with dots, dates in three parts, empty table cells, a row of one-digit cells for an ID \
          number, a table of people one a row, «Ông/bà», the box for the ID photo), guess what each \
          asks for and whose it is (Bên A / Bên B, cha / mẹ, chủ hộ…) from its label and the \
          headings above it, and keep the guesses as a map (JSON, by the file's SHA-256) the \
          person puts right with `corrections`. A template changed since it was learnt is learnt \
          again, keeping the old answers of the labels it still has. Tells the template's \
          spelling slips, never changes it. Lists the people and values `forms.fill` wants.",
    effects: &[Effect::ReadFiles, Effect::WriteFiles],
    featured: false,
};

pub struct LearnForm;

impl Command for LearnForm {
    type Params = LearnParams;
    type Output = Learned;

    fn meta(&self) -> &'static CommandMeta {
        &LEARN
    }

    fn plan(&self, _s: &mut Session<'_>, p: LearnParams) -> Result<Plan<Learned>, CmdError> {
        let template = open(&p.path)?;
        let dir = map_dir(p.map_dir.as_deref());
        let learnt = forms::learn(&template, &dir, &p.corrections).map_err(|e| {
            let code = if e.en.starts_with("no ") {
                ErrorCode::BadParams
            } else {
                ErrorCode::Io
            };
            cmd_error(code, e)
        })?;
        Ok(Plan::Done(learned(&template, learnt)))
    }
}

// ---------------------------------------------------------------------------
// forms.fill

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FillParams {
    /// The Word template (.docx).
    #[schemars(length(min = 1, max = 4096))]
    pub path: String,
    /// The folder the maps are kept in (as `forms.learn`'s).
    #[schemars(length(min = 1, max = 4096))]
    pub map_dir: Option<String>,
    /// Where the new file goes: a `.docx` path or a folder; by default a
    /// folder «Đã điền» beside the template. Never the template itself, never
    /// over a file already there.
    #[schemars(length(min = 1, max = 4096))]
    pub out: Option<String>,
    /// The person of each role (`forms.learn`'s `roles`): field → value.
    /// Dates as dd/mm/yyyy; `loai_the` («2021» / «2024») says who issued
    /// the card when its date does not.
    #[serde(default)]
    pub people: BTreeMap<String, Person>,
    /// The people of each table, one a row; rows are added when the table
    /// has too few.
    #[serde(default)]
    pub lists: BTreeMap<String, Vec<Person>>,
    /// The paper's own values (`forms.learn`'s `values`), by field; a blank
    /// the app does not know is given by its label.
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    /// Keep the dots after a value, as a hand fills a form (default), or
    /// leave none.
    #[serde(default = "yes")]
    pub keep_dots: bool,
    /// The ID photo for the box «dán ảnh 3 x 4» (JPEG or PNG).
    #[schemars(length(min = 1, max = 4096))]
    pub photo: Option<String>,
    /// Fill with the sample person «NGUYỄN VĂN MẪU» (and sample values) to
    /// see where the words fall; what is given above is put in over them.
    #[serde(default)]
    pub sample: bool,
    /// The day the paper is made (dd/mm/yyyy); today by default.
    #[schemars(length(min = 6, max = 10))]
    pub today: Option<String>,
}

fn yes() -> bool {
    true
}

impl Validate for FillParams {
    fn validate(&self) -> Result<(), CmdError> {
        if let Some(today) = &self.today
            && text::parse_date(today).is_none()
        {
            return Err(
                CmdError::new(ErrorCode::BadParams, "today: not a date (dd/mm/yyyy)")
                    .vi("Ngày làm giấy không đúng dạng ngày/tháng/năm"),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmptyBlank {
    pub n: usize,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FormFilled {
    /// The new Word file.
    pub path: String,
    /// The blanks filled, by number.
    pub filled: Vec<usize>,
    /// The blanks left as they were (nothing given for them).
    pub empty: Vec<EmptyBlank>,
    /// Rows added to tables that had too few.
    pub grown_rows: usize,
    /// The ID photo was put in its box.
    pub photo: bool,
    pub message: String,
}

static FILL: CommandMeta = CommandMeta {
    id: "forms.fill",
    label_vi: "Điền giấy tờ theo mẫu",
    label_en: "Fill A Form Template",
    doc: "Fill a Word template (.docx) learnt by `forms.learn` (learnt now when it was not) into a \
          NEW .docx: each blank gets the value of its field — from the person of its role \
          (`people`), the people of a table (`lists`, a row each, rows added when short) or the \
          paper's own values (`values`) — in the template's own formatting, the dots after a value \
          kept unless `keepDots` is false; «Ông/bà» by sex, the issuing office by the card's date, \
          the ID photo in its box. The template is never written; the file goes to «Đã điền» \
          beside it unless `out` names a place, named like «HĐ thuê trọ - P3 - <họ tên>.docx». \
          `sample` fills with «NGUYỄN VĂN MẪU» to check where the words fall. Customer data stays \
          on this machine.",
    effects: &[Effect::ReadFiles, Effect::WriteFiles],
    featured: false,
};

pub struct FillForm;

impl Command for FillForm {
    type Params = FillParams;
    type Output = FormFilled;

    fn meta(&self) -> &'static CommandMeta {
        &FILL
    }

    /// The customers, their photo and the paper's values stay out of the
    /// journal.
    fn private_params(&self) -> &'static [&'static str] {
        &["people", "lists", "values", "photo"]
    }

    fn plan(&self, _s: &mut Session<'_>, p: FillParams) -> Result<Plan<FormFilled>, CmdError> {
        let template = open(&p.path)?;
        let dir = map_dir(p.map_dir.as_deref());
        let learnt = forms::learn(&template, &dir, &[]).map_err(|e| cmd_error(ErrorCode::Io, e))?;
        let mut input = if p.sample {
            forms::sample()
        } else {
            forms::fill::Input::default()
        };
        for (role, person) in p.people {
            input.people.entry(role).or_default().extend(person);
        }
        for (role, list) in p.lists {
            input.lists.insert(role, list);
        }
        input.values.extend(p.values);
        input.keep_dots = p.keep_dots;
        input.today = p.today.as_deref().and_then(text::parse_date);
        if let Some(photo) = &p.photo {
            let bytes = std::fs::read(photo).map_err(|e| {
                CmdError::new(ErrorCode::NotFound, format!("{photo}: {e}"))
                    .vi(format!("Không mở được ảnh thẻ {photo}"))
            })?;
            let ext = Path::new(photo)
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            input.photo = Some((bytes, ext));
        }
        let out = p.out.as_deref().map(Path::new);
        let (path, filled) = forms::fill_to(&template, &learnt.map, &input, out)
            .map_err(|e| cmd_error(ErrorCode::Io, e))?;
        let message = format!(
            "Đã điền {}/{} chỗ trống vào {}",
            filled.filled.len(),
            learnt.map.blanks.len(),
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        Ok(Plan::Done(FormFilled {
            path: path.display().to_string(),
            filled: filled.filled,
            empty: filled
                .empty
                .into_iter()
                .map(|(n, label)| EmptyBlank { n, label })
                .collect(),
            grown_rows: filled.grown,
            photo: filled.photo,
            message,
        }))
    }
}

#[cfg(test)]
mod tests {
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Source};
    use serde_json::{Value, json};

    fn template(name: &str) -> String {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join("mau")
            .join(name)
            .display()
            .to_string()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("iai-forms-cmd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    use super::*;

    fn run(command: &str, args: Value) -> Result<Value, CmdError> {
        let mut engine = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        let mut s = engine.session(&mut ws);
        let reply = s.execute(CommandCall::new(command, args))?;
        Ok(reply.result().cloned().unwrap_or(Value::Null))
    }

    #[test]
    fn the_commands_learn_and_fill_the_rental_contract() {
        let dir = temp_dir("contract");
        let path = template("hop_dong_thue_tro_2026.docx");
        let before = std::fs::read(&path).unwrap();
        let maps = dir.join("maps");
        let learnt = run(
            "forms.learn",
            json!({"path": path, "mapDir": maps.display().to_string()}),
        )
        .unwrap();
        assert_eq!(learnt["status"], "new");
        assert!(
            learnt["message"]
                .as_str()
                .unwrap()
                .contains("HỢP ĐỒNG THUÊ PHÒNG TRỌ")
        );
        let roles: Vec<&str> = learnt["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect();
        assert!(
            roles.contains(&"ben_a") && roles.contains(&"ben_b"),
            "{roles:?}"
        );
        assert!(learnt["slips"].as_array().unwrap().len() >= 3);
        // The map is kept: a second learning finds it.
        let again = run(
            "forms.learn",
            json!({"path": path, "mapDir": maps.display().to_string()}),
        )
        .unwrap();
        assert_eq!(again["status"], "known");
        let filled = run(
            "forms.fill",
            json!({
                "path": path,
                "mapDir": maps.display().to_string(),
                "out": dir.display().to_string(),
                "sample": true,
                "today": "02/11/2026",
            }),
        )
        .unwrap();
        let out = filled["path"].as_str().unwrap();
        assert!(
            out.ends_with("HĐ thuê trọ - P3 - NGUYỄN VĂN MẪU.docx"),
            "{out}"
        );
        assert!(Path::new(out).is_file());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_template_or_a_wrong_answer_is_said_so() {
        let e = run("forms.learn", json!({"path": "/no/such/mau.docx"})).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        let dir = temp_dir("wrong");
        let e = run(
            "forms.learn",
            json!({
                "path": template("don_xin_viec.docx"),
                "mapDir": dir.display().to_string(),
                "corrections": [{"n": 9999, "field": "ho_ten"}],
            }),
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadParams);
        let e = run(
            "forms.fill",
            json!({"path": template("don_xin_viec.docx"), "today": "hôm qua"}),
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadParams);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the two commands answer on the four templates, printed:
    /// `cargo test -p iai-pro --lib print_the_replies -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_the_replies() {
        let dir = temp_dir("replies");
        let maps = dir.join("maps").display().to_string();
        for name in [
            "so_yeu_ly_lich.docx",
            "don_xin_viec.docx",
            "hop_dong_thue_tro_2026.docx",
            "mau_ct01_2026.docx",
        ] {
            let path = template(name);
            let learnt = run("forms.learn", json!({"path": path, "mapDir": maps})).unwrap();
            let roles: Vec<String> = learnt["roles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| {
                    let fields: Vec<&str> = r["fields"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|f| f["field"].as_str().unwrap())
                        .collect();
                    format!("{}[{}]", r["role"].as_str().unwrap(), fields.join(","))
                })
                .collect();
            let values: Vec<&str> = learnt["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["field"].as_str().unwrap())
                .collect();
            let slips: Vec<String> = learnt["slips"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| format!("{}→{} ×{}", s["found"], s["right"], s["count"]))
                .collect();
            eprintln!("forms.learn {name}\n  {}", learnt["message"]);
            eprintln!(
                "  known {} unknown {:?} photo {}",
                learnt["known"], learnt["unknown"], learnt["photo"]
            );
            eprintln!("  roles {}", roles.join(" "));
            eprintln!("  values {}", values.join(","));
            eprintln!("  slips {}", slips.join("; "));
            let filled = run(
                "forms.fill",
                json!({"path": path, "mapDir": maps, "out": dir.display().to_string(),
                       "sample": true, "today": "02/11/2026"}),
            )
            .unwrap();
            eprintln!("forms.fill {name} sample\n  {}", filled["message"]);
            eprintln!("  empty {}", filled["empty"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
