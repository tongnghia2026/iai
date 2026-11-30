//! «Điền giấy tờ theo mẫu» in "Nhờ AI làm", the app's side: the folder of
//! templates (remembered in prefs.json) and its templates, those picked and
//! the people `forms.learn` finds in them, each person's ID card photos —
//! dropped on their box, picked, or a regular customer's kept ones — and
//! what Gemini is asked to do with them: read the cards (their QR code
//! first), work the rest out from the person's words, fill new Word files
//! beside the templates. One person's box may take many customers' cards,
//! a paper each.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use iai_engine::{CommandCall, Reply};
use serde_json::Value;

use super::state::App;
use crate::ui::dialogs::{FORMS_WINDOW, FormRole, FormsView};

/// Where the folder of templates is remembered.
const FOLDER_PREF: &str = "forms_folder";
/// The photos of an ID card a box takes.
const PHOTOS: [&str; 5] = ["jpg", "jpeg", "png", "webp", "bmp"];
/// The files of one drop come one by one: a drop within this of the last on
/// the same box adds to it, a later one is the next customer's.
const ONE_DROP: Duration = Duration::from_secs(2);
/// The most photos one person's box holds (a table's box: everyone's).
const ONE_PERSON: usize = 4;
const MANY_PEOPLE: usize = 40;
/// Where `forms.fill` puts what it fills, beside the template.
pub(crate) const FILLED: &str = "Đã điền";
/// Where regular customers' card photos are kept, in the app's folder.
const REGULARS: &str = "khach_quen";
/// The longest name a regular customer is kept under.
const REGULAR_NAME: usize = 60;

/// What a file dialog of the panel was for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormsPick {
    Folder,
    /// The card photos of the person of this role.
    Cards(String),
}

/// A template picked, and the people `forms.learn` found in it.
#[derive(Clone, Debug)]
struct Picked {
    path: PathBuf,
    roles: Vec<FormRole>,
    error: Option<String>,
}

#[derive(Default)]
pub struct FormsErrand {
    folder: Option<PathBuf>,
    templates: Arc<Vec<PathBuf>>,
    /// The templates picked, in the order picked.
    picked: Vec<Picked>,
    cards: BTreeMap<String, Vec<PathBuf>>,
    /// The person whose box takes many customers' cards, a paper each.
    each: Option<String>,
    /// The regular customers kept, by name.
    regulars: Arc<Vec<String>>,
    /// The boxes as the window last drew them (none while it does not).
    zones: Vec<(String, egui::Rect)>,
    /// The box photos were last dropped on, and when.
    last_drop: Option<(String, Instant)>,
    /// Where `forms.learn` keeps its maps, when not its own folder (tests).
    maps: Option<PathBuf>,
    /// Where regular customers are kept, when not the app's folder (tests).
    regulars_dir: Option<PathBuf>,
}

/// What Gemini is sent for the template and the cards.
pub(crate) struct FormsAsk {
    pub(crate) title: String,
    pub(crate) prompt: String,
    /// Where the new file goes («Đã điền» beside the template).
    pub(crate) results: PathBuf,
    /// The folders of the photos, to read; the template's, to write in.
    pub(crate) read: Vec<PathBuf>,
    pub(crate) write: PathBuf,
}

impl FormsErrand {
    pub fn view(&self) -> FormsView {
        let error = self.picked.iter().find_map(|p| {
            let why = p.error.as_ref()?;
            Some(if self.picked.len() > 1 {
                format!("«{}»: {why}", stem(&p.path))
            } else {
                why.clone()
            })
        });
        FormsView {
            folder: self.folder.clone(),
            templates: Arc::clone(&self.templates),
            picked: self.picked.iter().map(|p| p.path.clone()).collect(),
            roles: self.roles(),
            cards: self.cards.clone(),
            each: self.each.clone(),
            regulars: Arc::clone(&self.regulars),
            zones: self.zones.clone(),
            error,
        }
    }

    /// The people of every template picked, each once: a role two templates
    /// share (the person making a CV and a job application) is one box.
    fn roles(&self) -> Vec<FormRole> {
        let mut roles: Vec<FormRole> = Vec::new();
        for role in self.picked.iter().flat_map(|p| &p.roles) {
            match roles.iter_mut().find(|r| r.role == role.role) {
                Some(known) => known.many |= role.many,
                None => roles.push(role.clone()),
            }
        }
        roles
    }

    /// The window opens: the folder of last time, its templates read again;
    /// the regular customers kept.
    pub(crate) fn load(&mut self) {
        let folder = self
            .folder
            .clone()
            .or_else(|| crate::core::prefs_store::get::<String>(FOLDER_PREF).map(PathBuf::from));
        if let Some(folder) = folder {
            self.look_in(folder);
        }
        self.read_regulars();
    }

    /// `forms.learn`'s maps kept in `dir`, out of the machine's own folder.
    #[cfg(test)]
    pub(crate) fn keep_maps_in(&mut self, dir: PathBuf) {
        self.maps = Some(dir);
    }

    /// Regular customers kept in `dir`, out of the machine's own folder.
    #[cfg(test)]
    pub(crate) fn keep_regulars_in(&mut self, dir: PathBuf) {
        self.regulars_dir = Some(dir);
    }

    /// The window is closed: dropped photos go where they always went.
    pub(crate) fn hide(&mut self) {
        self.zones.clear();
    }

    fn look_in(&mut self, folder: PathBuf) {
        self.templates = Arc::new(templates_in(&folder));
        self.folder = Some(folder);
    }

    /// The box of `role` takes many customers' cards: a table's, or the
    /// one that makes a paper for each.
    fn takes_many(&self, role: &str) -> bool {
        self.each.as_deref() == Some(role)
            || self
                .picked
                .iter()
                .flat_map(|p| &p.roles)
                .any(|r| r.role == role && r.many)
    }

    /// A paper for each customer whose cards are in `role`'s box, or not.
    /// One box at a time does; a box going back to one person keeps the
    /// last of its photos.
    fn set_each(&mut self, role: &str, on: bool) {
        let one_person = self.roles().iter().any(|r| r.role == role && !r.many);
        if on && one_person {
            self.each = Some(role.to_string());
        } else if self.each.as_deref() == Some(role) {
            self.each = None;
            if let Some(cards) = self.cards.get_mut(role)
                && cards.len() > ONE_PERSON
            {
                cards.drain(..cards.len() - ONE_PERSON);
            }
        }
    }

    /// The templates picked changed: a paper-each box stays only while a
    /// template still names its person, and one person only.
    fn settle(&mut self) {
        if let Some(role) = self.each.clone()
            && !self.roles().iter().any(|r| r.role == role && !r.many)
        {
            self.each = None;
        }
    }

    /// `paths` given the person of `role`: a box of one person's photos
    /// takes the new ones in their place, unless they come with the last
    /// drop on it; a table's box, or a paper-each one, adds them.
    fn put(&mut self, role: &str, paths: Vec<PathBuf>, one_drop: bool) {
        let many = self.takes_many(role);
        let cards = self.cards.entry(role.to_string()).or_default();
        if !many && !one_drop {
            cards.clear();
        }
        for path in paths {
            if !cards.contains(&path) {
                cards.push(path);
            }
        }
        let most = if many { MANY_PEOPLE } else { ONE_PERSON };
        if cards.len() > most {
            cards.drain(..cards.len() - most);
        }
    }

    /// The box at `at` (window points); with no point known, the first
    /// that has no photos yet.
    fn zone_at(&self, at: Option<egui::Pos2>) -> Option<String> {
        match at {
            Some(at) => self
                .zones
                .iter()
                .find(|(_, rect)| rect.contains(at))
                .map(|(role, _)| role.clone()),
            None => self
                .zones
                .iter()
                .find(|(role, _)| self.cards.get(role).is_none_or(Vec::is_empty))
                .or(self.zones.last())
                .map(|(role, _)| role.clone()),
        }
    }

    /// A photo dropped at `at`: taken by the box it fell on.
    fn take_drop(&mut self, path: &Path, at: Option<egui::Pos2>) -> bool {
        if self.zones.is_empty() || !is_photo(path) {
            return false;
        }
        let Some(role) = self.zone_at(at) else {
            return false;
        };
        let now = Instant::now();
        let one_drop = self
            .last_drop
            .as_ref()
            .is_some_and(|(r, t)| *r == role && now.duration_since(*t) < ONE_DROP);
        self.put(&role, vec![path.to_path_buf()], one_drop);
        self.last_drop = Some((role, now));
        true
    }

    /// What Gemini is asked for the templates picked, their people's cards
    /// and `note`; why not, when it cannot be.
    pub(crate) fn ask(&self, note: &str) -> Result<FormsAsk, String> {
        let templates: Vec<PathBuf> = self.picked.iter().map(|p| p.path.clone()).collect();
        let first = templates
            .first()
            .ok_or_else(|| "Chọn mẫu giấy trước".to_string())?;
        if let Some(gone) = templates.iter().find(|t| !t.is_file()) {
            return Err(format!("Không thấy file mẫu {}", gone.display()));
        }
        let write = first
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| "Mẫu giấy không nằm trong thư mục nào".to_string())?;
        let results = write.join(FILLED);
        std::fs::create_dir_all(&results)
            .map_err(|e| format!("Không tạo được thư mục {}: {e}", results.display()))?;
        let roles = self.roles();
        let people: Vec<(&FormRole, &[PathBuf])> = roles
            .iter()
            .map(|r| (r, self.cards.get(&r.role).map_or(&[][..], Vec::as_slice)))
            .collect();
        let mut read: Vec<PathBuf> = Vec::new();
        for (_, cards) in &people {
            for dir in cards.iter().filter_map(|p| p.parent()) {
                if !read.iter().any(|d| d == dir) {
                    read.push(dir.to_path_buf());
                }
            }
        }
        let names: Vec<String> = templates.iter().map(|t| stem(t)).collect();
        let named = match names.len() {
            1..=3 => names.join(" + "),
            n => format!("{} + {} mẫu khác", names[0], n - 1),
        };
        Ok(FormsAsk {
            title: format!("iAi · Điền giấy · {named}"),
            prompt: prompt(&templates, &results, &people, self.each.as_deref(), note),
            results,
            read,
            write,
        })
    }

    /// Where regular customers are kept.
    fn regulars_root(&self) -> Option<PathBuf> {
        self.regulars_dir
            .clone()
            .or_else(|| super::autosave::iai_data_dir().map(|d| d.join(REGULARS)))
    }

    fn read_regulars(&mut self) {
        let mut names: Vec<String> = self
            .regulars_root()
            .and_then(|root| std::fs::read_dir(root).ok())
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        self.regulars = Arc::new(names);
    }

    /// The photos in `role`'s box kept as the regular customer `name`
    /// (copied, so that the chat app's photos may go); the box then holds
    /// the kept copies. The name they are kept under.
    fn keep_regular(&mut self, role: &str, name: &str) -> Result<String, String> {
        let name = regular_name(name).ok_or_else(|| "Gõ tên khách quen trước".to_string())?;
        let photos = self
            .cards
            .get(role)
            .filter(|c| !c.is_empty())
            .cloned()
            .ok_or_else(|| "Ô này chưa có ảnh căn cước".to_string())?;
        let root = self
            .regulars_root()
            .ok_or_else(|| "Máy không có thư mục dữ liệu cho iAi".to_string())?;
        let dir = root.join(&name);
        let fresh = root.join(format!(".{name}.moi"));
        let failed = |e: std::io::Error| format!("Không lưu được khách quen: {e}");
        let _ = std::fs::remove_dir_all(&fresh);
        std::fs::create_dir_all(&fresh).map_err(failed)?;
        for (n, photo) in photos.iter().enumerate() {
            let file = photo
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("{n}.jpg"));
            let to = if fresh.join(&file).exists() {
                fresh.join(format!("{n}_{file}"))
            } else {
                fresh.join(file)
            };
            if let Err(e) = std::fs::copy(photo, &to) {
                let _ = std::fs::remove_dir_all(&fresh);
                return Err(failed(e));
            }
        }
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(failed)?;
        }
        std::fs::rename(&fresh, &dir).map_err(failed)?;
        self.cards.insert(role.to_string(), photos_in(&dir));
        self.read_regulars();
        Ok(name)
    }

    /// The folder of the regular customer `name`, while they are kept.
    fn regular_dir(&self, name: &str) -> Result<PathBuf, String> {
        self.regulars_root()
            .map(|root| root.join(name))
            .filter(|_| self.regulars.iter().any(|n| n == name))
            .ok_or_else(|| format!("Không còn khách quen «{name}»"))
    }

    /// The regular customer `name`'s photos in `role`'s box.
    fn recall_regular(&mut self, role: &str, name: &str) -> Result<(), String> {
        let photos = photos_in(&self.regular_dir(name)?);
        if photos.is_empty() {
            return Err(format!("Khách quen «{name}» không còn ảnh nào"));
        }
        self.cards.insert(role.to_string(), photos);
        Ok(())
    }

    /// The regular customer `name` forgotten: their kept photos deleted,
    /// and taken out of the boxes.
    fn forget_regular(&mut self, name: &str) -> Result<(), String> {
        let dir = self.regular_dir(name)?;
        std::fs::remove_dir_all(&dir).map_err(|e| format!("Không xóa được: {e}"))?;
        for cards in self.cards.values_mut() {
            cards.retain(|p| !p.starts_with(&dir));
        }
        self.cards.retain(|_, c| !c.is_empty());
        self.read_regulars();
        Ok(())
    }
}

/// A regular customer's name as a folder may carry it: none when nothing
/// is left of it.
fn regular_name(text: &str) -> Option<String> {
    let name: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .take(REGULAR_NAME)
        .collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    (!name.is_empty()).then(|| name.to_string())
}

/// The card photos in `dir`, by name.
fn photos_in(dir: &Path) -> Vec<PathBuf> {
    let mut photos: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_photo(p))
        .collect();
    photos.sort();
    photos
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| PHOTOS.iter().any(|p| e.eq_ignore_ascii_case(p)))
}

/// The Word templates of `folder`, by name: its `.docx` files, not Word's
/// own `~$` lock files.
pub fn templates_in(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("docx"))
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("~$"))
        })
        .collect();
    found.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    found
}

/// The ask for `templates`: whose cards are where, the person's words, and
/// how the work is done with iAi's commands. `each`: the person whose box
/// holds many customers' cards, a paper each.
fn prompt(
    templates: &[PathBuf],
    results: &Path,
    people: &[(&FormRole, &[PathBuf])],
    each: Option<&str>,
    note: &str,
) -> String {
    let names: Vec<String> = templates.iter().map(|t| format!("«{}»", stem(t))).collect();
    let job = match names.len() {
        1 => format!("Điền mẫu Word {} cho khách", names[0]),
        n => format!("Điền {n} mẫu Word ({}) cho khách", names.join(", ")),
    };
    let job = if each.is_some() {
        format!("{job}, mỗi khách một giấy")
    } else {
        job
    };
    let template = match templates {
        [one] => format!("Mẫu: {}", one.display()),
        many => many.iter().fold(
            "Các mẫu (điền đủ từng mẫu):".to_string(),
            |all, t| format!("{all}\n- {}", t.display()),
        ),
    };
    let mut cards = String::new();
    let mut each_vi = String::new();
    for (role, photos) in people {
        let photos = if photos.is_empty() {
            "chưa có ảnh".to_string()
        } else {
            photos
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" ; ")
        };
        let many = if each == Some(role.role.as_str()) {
            each_vi = role.role_vi.clone();
            ", NHIỀU KHÁCH: mỗi khách một giấy riêng"
        } else if role.many {
            ", một bảng nhiều người: ảnh của mọi người"
        } else {
            ""
        };
        cards.push_str(&format!(
            "- {} (mã «{}»{many}): {photos}\n",
            role.role_vi, role.role
        ));
    }
    if cards.is_empty() {
        cards.push_str("- (mẫu này không có ô người nào)\n");
    }
    let note: String = note.trim().chars().take(2000).collect();
    let note = if note.is_empty() {
        "(không có)".to_string()
    } else {
        note
    };
    let (read_each, fill_each) = match each {
        Some(code) => (
            format!(
                " Ô «{each_vi}» (mã «{code}») là nhiều khách: gọi forms.read_card cho TỪNG ảnh một \
({{\"paths\": [một ảnh]}}), rồi gom các ảnh cùng số căn cước thành một khách (mặt trước + mặt \
sau); ảnh không đọc được số thì xem bằng iai_file_contact_sheet để biết là của ai."
            ),
            format!(
                " Mỗi khách của ô «{each_vi}» một lần forms.fill riêng (cho từng mẫu): mã người \
«{code}» là khách đó, những người khác giữ nguyên; không gộp hai khách vào một file. Yêu cầu có \
thể nói riêng cho từng khách (theo tên, theo thứ tự, số phòng…); điều nói chung thì dùng cho mọi \
khách."
            ),
        ),
        None => (String::new(), String::new()),
    };
    let each_template = if templates.len() > 1 {
        " cho từng mẫu (cùng một người thì đọc thẻ một lần, dùng cho mọi mẫu)"
    } else {
        ""
    };
    format!(
        "\
Đây là việc người dùng bấm gửi từ nút «Nhờ AI làm» trong app iAi. Họ đang nhìn màn hình iAi, \
không ngồi trả lời câu hỏi, nên đừng hỏi lại: chỗ nào không chắc thì chọn cách hợp lý nhất và \
nói rõ ở câu trả lời cuối.

Việc: {job}, theo ảnh căn cước và yêu cầu dưới đây.
{template}
Thư mục kết quả: {results}
Ảnh căn cước của từng người:
{cards}Yêu cầu của người dùng: {note}

Quy tắc:
- Chỉ dùng các công cụ MCP của máy chủ «iai». Không dùng terminal, không viết chương trình riêng, \
không dùng trợ lý vẽ ảnh.
- Mở đầu bằng iai_task_begin với request là dòng «Việc» ở trên.
- Không sửa, không xóa, không đổi tên file mẫu và ảnh của khách; file điền xong chỉ nằm trong thư \
mục kết quả. Thông tin của khách chỉ dùng cho giấy này.
- Xong: gọi iai_task_end (status \"done\" khi đã điền; \"failed\" khi không làm được).
- Câu trả lời cuối: vài dòng tiếng Việt: các file Word mới ở đâu, đã điền gì theo yêu cầu (các con \
số, ngày tháng đã tính), ô nào còn trống, chỗ nào người dùng cần xem lại.

Cách làm:
1. iai_command_run forms.learn {{\"path\": \"<mẫu>\"}}{each_template}: các người cần điền (roles: \
mã người, các trường), thông tin của giấy (values) và từng chỗ trống (blanks, có dòng chữ quanh nó).
2. Mỗi người có ảnh: iai_command_run forms.read_card {{\"paths\": [ảnh của người đó]}}. Trường đọc \
từ mã QR là chính xác: dùng nguyên. Trường còn thiếu (thường là họ tên, nơi thường trú, ngày cấp \
khi mã QR không đọc được) thì xem ảnh bằng iai_file_contact_sheet với cellPx lớn rồi tự đọc chữ in \
trên thẻ, đúng dấu tiếng Việt; số căn cước có 12 chữ số. Chữ không đọc chắc thì để trống, đừng \
đoán. Bảng nhiều người: tách ảnh ra từng người trước.{read_each}
3. Từ yêu cầu, tính các thông tin của giấy: ngày bắt đầu, ngày hết hạn theo thời hạn, số tiền, \
số tiền bằng chữ, tiền cọc… Ngày viết dd/mm/yyyy. Điều yêu cầu không nói và ảnh không có thì để \
trống.
4. iai_command_run forms.fill {{\"path\": \"<mẫu>\", \"out\": \"<thư mục kết quả>\", \"people\": \
{{\"<mã người>\": {{\"<trường>\": \"<giá trị>\"}}}}, \"lists\": {{\"<mã bảng>\": [{{…}}, …]}}, \
\"values\": {{\"<trường>\": \"<giá trị>\"}}}}, đúng mã người và tên trường forms.learn trả về; chỗ \
trống không có tên trường thì đưa vào values bằng dòng chữ của nó. Điền một lần cho đủ.{fill_each}
5. Xem phần «empty» forms.fill trả về: ô nào còn điền được thì điền lại một lần nữa (ra file mới); \
không thì kể ra ở câu trả lời cuối.
",
        results = results.display(),
    )
}

impl App {
    /// A command of the panel's: true when `call` was one.
    pub(in crate::app) fn forms_step(&mut self, call: &CommandCall) -> bool {
        if call.command != FORMS_WINDOW {
            return false;
        }
        let args = &call.args;
        let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_string);
        match args.get("op").and_then(Value::as_str).unwrap_or_default() {
            "folder" => self.forms_pick(FormsPick::Folder),
            "template" => {
                if let Some(path) = text("path") {
                    self.forms_learn(PathBuf::from(path), true);
                }
            }
            "toggle" => {
                if let Some(path) = text("path").map(PathBuf::from) {
                    let forms = &mut self.shell.forms;
                    if forms.picked.iter().any(|p| p.path == path) {
                        forms.picked.retain(|p| p.path != path);
                        forms.settle();
                    } else {
                        self.forms_learn(path, false);
                    }
                }
            }
            "each" => {
                if let Some(role) = text("role") {
                    let on = args.get("on").and_then(Value::as_bool).unwrap_or(false);
                    self.shell.forms.set_each(&role, on);
                }
            }
            "keep" => {
                if let (Some(role), Some(name)) = (text("role"), text("name")) {
                    self.shell.status_msg = match self.shell.forms.keep_regular(&role, &name) {
                        Ok(name) => format!("Đã lưu khách quen «{name}»"),
                        Err(why) => why,
                    };
                }
            }
            "recall" => {
                if let (Some(role), Some(name)) = (text("role"), text("name"))
                    && let Err(why) = self.shell.forms.recall_regular(&role, &name)
                {
                    self.shell.status_msg = why;
                }
            }
            "forget" => {
                if let Some(name) = text("name") {
                    self.shell.status_msg = match self.shell.forms.forget_regular(&name) {
                        Ok(()) => format!("Đã quên khách quen «{name}»"),
                        Err(why) => why,
                    };
                }
            }
            "pick" => {
                if let Some(role) = text("role") {
                    self.forms_pick(FormsPick::Cards(role));
                }
            }
            "clear" => {
                if let Some(role) = text("role") {
                    self.shell.forms.cards.remove(&role);
                }
            }
            "zones" => {
                self.shell.forms.zones = args
                    .get("zones")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|z| {
                        let role = z.get("role")?.as_str()?.to_string();
                        let r: Vec<f32> = z
                            .get("rect")?
                            .as_array()?
                            .iter()
                            .filter_map(|v| v.as_f64().map(|v| v as f32))
                            .collect();
                        let [x0, y0, x1, y1] = r[..] else {
                            return None;
                        };
                        let rect = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
                        Some((role, rect))
                    })
                    .collect();
            }
            // Opened as a double click in Explorer would: in Word.
            "open_file" => {
                let paths = args
                    .get("paths")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .chain(text("path"));
                for path in paths {
                    iai_platform::file_manager::open_folder(std::path::Path::new(&path));
                }
            }
            _ => {}
        }
        true
    }

    /// The template at `path` learnt: the people it names get a box each.
    /// `only`: it is the one template picked, else one more.
    fn forms_learn(&mut self, path: PathBuf, only: bool) {
        let mut args = serde_json::json!({"path": path.display().to_string()});
        if let Some(maps) = &self.shell.forms.maps {
            args["mapDir"] = Value::String(maps.display().to_string());
        }
        let reply = self.execute_command(CommandCall::new("forms.learn", args));
        let picked = match reply {
            Ok(Reply::Done { result, .. }) => Picked {
                path,
                roles: result
                    .get("roles")
                    .and_then(|r| serde_json::from_value::<Vec<FormRole>>(r.clone()).ok())
                    .unwrap_or_default(),
                error: None,
            },
            Ok(_) => return,
            Err(e) => Picked {
                path,
                roles: Vec::new(),
                error: Some(crate::app::engine::error_line(&e)),
            },
        };
        let forms = &mut self.shell.forms;
        if only {
            forms.picked.clear();
        }
        forms.picked.retain(|p| p.path != picked.path);
        forms.picked.push(picked);
        forms.settle();
    }

    /// A photo dropped on the window: taken by the person's box it fell on,
    /// while "Nhờ AI làm" shows them.
    pub(in crate::app) fn forms_take_drop(&mut self, path: &Path) -> bool {
        if !self.shell.errands.open || self.shell.forms.zones.is_empty() {
            return false;
        }
        let ppp = self.win.egui_ctx.pixels_per_point();
        let at = self
            .win
            .window
            .as_ref()
            .and_then(|w| super::cursor::pointer_on(w))
            .map(|(x, y)| egui::pos2(x / ppp, y / ppp));
        let taken = self.shell.forms.take_drop(path, at);
        if taken && let Some(w) = &self.win.window {
            w.request_redraw();
        }
        taken
    }

    /// Ask for the folder of templates or a person's card photos; the
    /// answer comes back through `poll_file_dialog`, to
    /// [`Self::forms_picked`].
    fn forms_pick(&mut self, pick: FormsPick) {
        if self.jobs.pending_file_dialog.is_some() {
            return;
        }
        let Some(window) = self.win.window.as_ref() else {
            return;
        };
        let parent = crate::file_io::dialog_parent(window);
        let job = crate::app::jobs::Job::spawn("file-dialog", move || {
            use crate::file_io::{dialog_pick_folder, dialog_pick_many};
            let picked = match &pick {
                FormsPick::Folder => {
                    dialog_pick_folder(parent, "Chọn thư mục chứa các file Word mẫu")
                        .map(|p| vec![p])
                }
                FormsPick::Cards(_) => dialog_pick_many(
                    parent,
                    "Chọn ảnh căn cước (mặt trước, mặt sau)",
                    "Ảnh",
                    &PHOTOS,
                ),
            };
            if let Some(paths) = picked.filter(|p| !p.is_empty()) {
                return Some(crate::file_io::FileDialogResult::PickedForForms(
                    pick, paths,
                ));
            }
            None
        });
        self.jobs.pending_file_dialog = Some(job);
    }

    /// The folder of templates or a person's card photos picked.
    pub(in crate::app) fn forms_picked(&mut self, pick: FormsPick, paths: Vec<PathBuf>) {
        match pick {
            FormsPick::Cards(role) => self.shell.forms.put(&role, paths, false),
            FormsPick::Folder => {
                let Some(folder) = paths.into_iter().next() else {
                    return;
                };
                crate::core::prefs_store::set(FOLDER_PREF, &folder.display().to_string());
                let forms = &mut self.shell.forms;
                forms.look_in(folder);
                let templates = Arc::clone(&forms.templates);
                forms.picked.retain(|p| templates.contains(&p.path));
                forms.settle();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::errands::native;
    use crate::ui::UiActions;
    use serde_json::json;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("iai_forms_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn role(role: &str, vi: &str, many: bool) -> FormRole {
        FormRole {
            role: role.to_string(),
            role_vi: vi.to_string(),
            many,
        }
    }

    fn rect(x0: f32, x1: f32) -> egui::Rect {
        egui::Rect::from_min_max(egui::pos2(x0, 100.0), egui::pos2(x1, 160.0))
    }

    fn picked(path: &str, roles: Vec<FormRole>) -> Picked {
        Picked {
            path: PathBuf::from(path),
            roles,
            error: None,
        }
    }

    /// A contract's two sides drawn side by side, and a table of people.
    fn contract() -> FormsErrand {
        FormsErrand {
            picked: vec![picked(
                "C:/mau/hợp đồng.docx",
                vec![
                    role("ben_a", "Bên A", false),
                    role("ben_b", "Bên B", false),
                    role("thanh_vien", "Thành viên", true),
                ],
            )],
            zones: vec![
                ("ben_a".to_string(), rect(0.0, 200.0)),
                ("ben_b".to_string(), rect(210.0, 400.0)),
                (
                    "thanh_vien".to_string(),
                    rect(0.0, 400.0).translate(egui::vec2(0.0, 70.0)),
                ),
            ],
            ..FormsErrand::default()
        }
    }

    #[test]
    fn a_photo_dropped_on_a_box_goes_to_its_person() {
        let mut forms = contract();
        let on_b = Some(egui::pos2(300.0, 130.0));
        // One drop of two files: both to Bên B.
        assert!(forms.take_drop(Path::new("C:/zalo/b1.jpg"), on_b));
        assert!(forms.take_drop(Path::new("C:/zalo/b2.JPG"), on_b));
        assert_eq!(forms.cards["ben_b"].len(), 2);
        assert!(!forms.cards.contains_key("ben_a"));
        // Not a photo, or not on a box: opened as it always was.
        assert!(!forms.take_drop(Path::new("C:/zalo/hop_dong.docx"), on_b));
        assert!(!forms.take_drop(Path::new("C:/zalo/x.jpg"), Some(egui::pos2(205.0, 130.0))));
        // The next customer's card on the same box takes the old one's place.
        forms.last_drop = None;
        assert!(forms.take_drop(Path::new("C:/zalo/moi.jpg"), on_b));
        assert_eq!(forms.cards["ben_b"], vec![PathBuf::from("C:/zalo/moi.jpg")]);
        // A table's box keeps everyone's.
        let on_table = Some(egui::pos2(50.0, 200.0));
        for n in 0..3 {
            forms.last_drop = None;
            assert!(forms.take_drop(Path::new(&format!("C:/zalo/tv{n}.jpg")), on_table));
        }
        assert_eq!(forms.cards["thanh_vien"].len(), 3);
        // Where the pointer is not known: the first box still empty.
        assert!(forms.take_drop(Path::new("C:/zalo/a.jpg"), None));
        assert_eq!(forms.cards["ben_a"].len(), 1);
        // No boxes drawn: nothing is taken.
        forms.hide();
        assert!(!forms.take_drop(Path::new("C:/zalo/c.jpg"), on_b));
    }

    #[test]
    fn the_ask_says_whose_cards_are_where_and_how_the_paper_is_filled() {
        let template = &PathBuf::from(native(r"C:\mau\hợp đồng thuê nhà.docx"));
        let results = &PathBuf::from(native(r"C:\mau\Đã điền"));
        let a = role("ben_a", "Bên A (bên cho thuê)", false);
        let b = role("ben_b", "Bên B (bên thuê)", false);
        let photos = [
            PathBuf::from(native(r"C:\zalo\a1.jpg")),
            PathBuf::from(native(r"C:\zalo\a2.jpg")),
        ];
        let people = [(&a, &photos[..]), (&b, &[][..])];
        let templates = [template.to_path_buf()];
        let ask = prompt(
            &templates,
            results,
            &people,
            None,
            "  thuê 12 tháng từ 01/12/2026, 5 triệu/tháng ",
        );
        for said in [
            "Việc: Điền mẫu Word «hợp đồng thuê nhà» cho khách",
            r"Mẫu: C:\mau\hợp đồng thuê nhà.docx",
            r"Thư mục kết quả: C:\mau\Đã điền",
            r"- Bên A (bên cho thuê) (mã «ben_a»): C:\zalo\a1.jpg ; C:\zalo\a2.jpg",
            "- Bên B (bên thuê) (mã «ben_b»): chưa có ảnh",
            "Yêu cầu của người dùng: thuê 12 tháng từ 01/12/2026, 5 triệu/tháng\n",
            "forms.learn",
            "forms.read_card",
            "iai_file_contact_sheet",
            "forms.fill",
            "\"out\": \"<thư mục kết quả>\"",
            "bằng chữ",
            "iai_task_begin",
            "iai_task_end",
            "không dùng trợ lý vẽ ảnh",
        ] {
            assert!(ask.contains(&native(said)), "{said}\n{ask}");
        }
        assert!(!ask.contains("NHIỀU KHÁCH") && !ask.contains("cho từng mẫu"));
        assert!(
            prompt(&templates, results, &people, None, " ")
                .contains("Yêu cầu của người dùng: (không có)")
        );
    }

    #[test]
    fn the_ask_for_many_customers_reads_each_photo_and_fills_a_paper_each() {
        let templates = [
            PathBuf::from(native(r"C:\mau\hợp đồng thuê nhà.docx")),
            PathBuf::from(native(r"C:\mau\CT01.docx")),
        ];
        let a = role("ben_a", "Bên A (bên cho thuê)", false);
        let b = role("ben_b", "Bên B (bên thuê)", false);
        let tenants = [
            PathBuf::from(native(r"C:\zalo\p1.jpg")),
            PathBuf::from(native(r"C:\zalo\p2.jpg")),
            PathBuf::from(native(r"C:\zalo\p3.jpg")),
        ];
        let people = [(&a, &[][..]), (&b, &tenants[..])];
        let ask = prompt(
            &templates,
            &PathBuf::from(native(r"C:\mau\Đã điền")),
            &people,
            Some("ben_b"),
            "phòng 1 anh Nam 2 triệu, phòng 2 chị Lan 2,5 triệu",
        );
        for said in [
            "Việc: Điền 2 mẫu Word («hợp đồng thuê nhà», «CT01») cho khách, mỗi khách một giấy",
            "Các mẫu (điền đủ từng mẫu):\n- C:\\mau\\hợp đồng thuê nhà.docx\n- C:\\mau\\CT01.docx",
            r"- Bên B (bên thuê) (mã «ben_b», NHIỀU KHÁCH: mỗi khách một giấy riêng): C:\zalo\p1.jpg",
            "forms.read_card cho TỪNG ảnh một",
            "cùng số căn cước",
            "Mỗi khách của ô «Bên B (bên thuê)» một lần forms.fill riêng",
            "không gộp hai khách vào một file",
            "cho từng mẫu (cùng một người thì đọc thẻ một lần",
        ] {
            assert!(ask.contains(&native(said)), "{said}\n{ask}");
        }
    }

    #[test]
    fn a_box_may_take_many_customers_a_paper_each_one_box_at_a_time() {
        let mut forms = contract();
        let on_b = Some(egui::pos2(300.0, 130.0));
        forms.set_each("ben_b", true);
        assert_eq!(forms.view().each.as_deref(), Some("ben_b"));
        // Drops a while apart all stay: they are different customers.
        for n in 0..6 {
            forms.last_drop = None;
            assert!(forms.take_drop(Path::new(&format!("C:/zalo/k{n}.jpg")), on_b));
        }
        assert_eq!(forms.cards["ben_b"].len(), 6);
        // A table, or a person no template names, cannot.
        forms.set_each("thanh_vien", true);
        forms.set_each("ai_do", true);
        assert_eq!(forms.each.as_deref(), Some("ben_b"));
        // Another box takes it over; the first goes back to one person.
        forms.set_each("ben_a", true);
        assert_eq!(forms.each.as_deref(), Some("ben_a"));
        forms.set_each("ben_a", false);
        assert_eq!(forms.each, None);
        forms.set_each("ben_b", true);
        forms.set_each("ben_b", false);
        assert_eq!(forms.cards["ben_b"].len(), ONE_PERSON);
        // A template picked without the person: the paper-each box goes.
        forms.set_each("ben_b", true);
        forms.picked = vec![picked(
            "C:/mau/đơn.docx",
            vec![role("chinh", "Người làm đơn", false)],
        )];
        forms.settle();
        assert_eq!(forms.each, None);
    }

    #[test]
    fn templates_picked_together_share_a_box_for_the_same_person() {
        let mut forms = FormsErrand {
            picked: vec![
                picked(
                    "C:/mau/đơn xin việc.docx",
                    vec![role("chinh", "Người làm đơn", false)],
                ),
                picked(
                    "C:/mau/sơ yếu lý lịch.docx",
                    vec![
                        role("chinh", "Người khai", false),
                        role("cha", "Cha", false),
                    ],
                ),
            ],
            ..FormsErrand::default()
        };
        let roles: Vec<String> = forms.roles().into_iter().map(|r| r.role).collect();
        assert_eq!(roles, ["chinh", "cha"]);
        let view = forms.view();
        assert_eq!(view.picked.len(), 2);
        assert_eq!(view.error, None);
        // One that could not be learnt says which.
        forms.picked[1].error = Some("hỏng".to_string());
        assert_eq!(
            forms.view().error.as_deref(),
            Some("«sơ yếu lý lịch»: hỏng")
        );
    }

    #[test]
    fn a_regular_customer_is_kept_recalled_and_forgotten() {
        let dir = temp("regulars");
        let zalo = temp("regulars_zalo");
        let mut forms = contract();
        forms.keep_regulars_in(dir.join("kept"));
        for side in ["truoc.jpg", "sau.jpg"] {
            std::fs::write(zalo.join(side), b"jpg").unwrap();
        }
        forms.put(
            "ben_a",
            vec![zalo.join("truoc.jpg"), zalo.join("sau.jpg")],
            false,
        );
        assert!(forms.keep_regular("ben_b", "Lan").is_err(), "an empty box");
        assert!(forms.keep_regular("ben_a", "  ..  ").is_err(), "no name");
        let name = forms.keep_regular("ben_a", "  Chủ trọ:  Lan ").unwrap();
        assert_eq!(name, "Chủ trọ- Lan");
        assert_eq!(*forms.view().regulars, vec![name.clone()]);
        // The box now holds the kept copies: the chat app's may go.
        let kept = dir.join("kept").join(&name);
        assert_eq!(
            forms.cards["ben_a"],
            vec![kept.join("sau.jpg"), kept.join("truoc.jpg")]
        );
        let _ = std::fs::remove_dir_all(&zalo);
        // Kept again from its own copies: still there.
        forms.keep_regular("ben_a", &name).unwrap();
        assert_eq!(forms.cards["ben_a"].len(), 2);
        assert!(forms.cards["ben_a"].iter().all(|p| p.is_file()));

        forms.cards.clear();
        forms.recall_regular("ben_b", &name).unwrap();
        assert_eq!(forms.cards["ben_b"].len(), 2);
        assert!(forms.recall_regular("ben_b", "không ai").is_err());
        // Forgotten: the photos go, from the folder and the boxes.
        forms.forget_regular(&name).unwrap();
        assert!(!kept.exists());
        assert!(forms.view().regulars.is_empty());
        assert!(!forms.cards.contains_key("ben_b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn ask(app: &mut App, args: Value) {
        let mut actions = UiActions::default();
        actions.run(FORMS_WINDOW, args);
        app.handle_command_actions(&mut actions);
    }

    #[test]
    fn a_template_picked_is_learnt_into_its_people_and_sent_with_their_cards() {
        let dir = temp("errand");
        let template = dir.join("đơn xin việc.docx");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("crates/iai-pro/testdata/mau/don_xin_viec.docx");
        std::fs::copy(&source, &template).unwrap();
        let zalo = temp("errand_zalo");
        let mut app = App::new();
        app.shell.forms.keep_maps_in(dir.join("maps"));
        app.forms_picked(FormsPick::Folder, vec![dir.clone()]);
        assert_eq!(*app.shell.forms.view().templates, vec![template.clone()]);

        let path = template.display().to_string();
        ask(&mut app, json!({"op": "template", "path": path}));
        let view = app.shell.forms.view();
        assert_eq!(view.error, None);
        assert_eq!(view.picked, vec![template.clone()]);
        let main = view
            .roles
            .first()
            .expect("the person making the paper")
            .clone();
        assert_eq!(main.role, "chinh");

        // Their card picked; the boxes drawn, then not.
        let card = zalo.join("truoc.jpg");
        app.forms_picked(FormsPick::Cards(main.role.clone()), vec![card.clone()]);
        ask(
            &mut app,
            json!({"op": "zones", "zones": [{"role": "chinh", "rect": [10.0, 20.0, 400.0, 82.0]}]}),
        );
        assert_eq!(app.shell.forms.zones.len(), 1);
        ask(&mut app, json!({"op": "zones", "zones": []}));
        assert!(app.shell.forms.zones.is_empty());

        let sent = app.shell.forms.ask("làm công nhân may").unwrap();
        assert_eq!(sent.title, "iAi · Điền giấy · đơn xin việc");
        assert_eq!(sent.results, dir.join(FILLED));
        assert!(sent.results.is_dir());
        assert_eq!(sent.read, vec![zalo.clone()]);
        assert_eq!(sent.write, dir);
        assert!(sent.prompt.contains(&card.display().to_string()));
        assert!(
            sent.prompt
                .contains("Yêu cầu của người dùng: làm công nhân may")
        );

        ask(&mut app, json!({"op": "clear", "role": "chinh"}));
        assert!(app.shell.forms.view().cards.is_empty());
        // A second template ticked, then unticked.
        let cv = dir.join("sơ yếu lý lịch.docx");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("crates/iai-pro/testdata/mau/so_yeu_ly_lich.docx"),
            &cv,
        )
        .unwrap();
        let cv_path = cv.display().to_string();
        ask(&mut app, json!({"op": "toggle", "path": cv_path}));
        let view = app.shell.forms.view();
        assert_eq!(view.picked, vec![template.clone(), cv.clone()]);
        assert_eq!(
            view.roles.iter().filter(|r| r.role == "chinh").count(),
            1,
            "{:?}",
            view.roles
        );
        let both = app.shell.forms.ask("").unwrap();
        assert_eq!(
            both.title,
            "iAi · Điền giấy · đơn xin việc + sơ yếu lý lịch"
        );
        assert!(both.prompt.contains(&cv_path));
        ask(&mut app, json!({"op": "toggle", "path": cv_path}));
        assert_eq!(app.shell.forms.view().picked, vec![template.clone()]);
        // A template that is not there is said so.
        ask(
            &mut app,
            json!({"op": "template", "path": dir.join("không có.docx").display().to_string()}),
        );
        assert!(app.shell.forms.view().error.is_some());
        assert!(app.shell.forms.ask("").is_err());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&zalo);
    }

    #[test]
    fn the_templates_of_a_folder_are_its_word_files_by_name() {
        let dir = temp("folder");
        for name in ["b.docx", "A.DOCX", "~$b.docx", "ghi chú.txt"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let names: Vec<String> = templates_in(&dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["A.DOCX", "b.docx"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
