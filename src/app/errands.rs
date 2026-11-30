//! "Nhờ AI làm": the person picks a job and a folder; iAi writes what to
//! ask, holds it as an errand until the relay Antigravity runs takes it
//! (see `crate::antigravity`), and follows the agent's work on the window:
//! each command it runs, its task's end. "Dừng" refuses its next calls.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use iai_automation::Grants;
use iai_automation::bridge::{Errand, Op, Request};
use iai_engine::{CmdError, ErrorCode};
use serde_json::Value;

use super::quick_tasks::RESULTS;
use super::state::App;
use crate::ui::{AntigravityState, ErrandForm, ErrandIntent, ErrandJob, ErrandRunView, ErrandView};

/// How long the relay may be unheard before Antigravity is started.
const RELAY_WAIT: Duration = Duration::from_secs(6);
/// How long an errand may wait for the relay to take it.
const TAKE_WAIT: Duration = Duration::from_secs(90);
/// How long the agent may be silent before the errand is given up.
const QUIET: Duration = Duration::from_secs(20 * 60);
/// An agent whose turn ended with its work not done is nudged on after
/// this long, at most `NUDGES` times (plan 08/11, M1.5.5).
const NUDGE_AFTER: Duration = Duration::from_secs(90);
const NUDGES: u32 = 3;
/// How often the agent's transcript is looked at for its turn's end.
const LOOK_EVERY: Duration = Duration::from_secs(10);
/// How long "Dừng" holds the agent off.
const STOP_HOLD: Duration = Duration::from_secs(10 * 60);
/// How often Antigravity's setup is read again while the window is open.
const SETUP_FRESH: Duration = Duration::from_secs(5);
/// The longest note taken from the person.
const MAX_NOTE: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stage {
    /// Held for the relay.
    Waiting,
    /// The relay handed it on: a conversation in Antigravity.
    Sent,
    /// The agent began its task.
    Working,
    Done,
    Failed(String),
    Stopped,
}

impl Stage {
    fn running(&self) -> bool {
        matches!(self, Stage::Waiting | Stage::Sent | Stage::Working)
    }
}

/// The errand under way, or the last one.
pub(crate) struct Under {
    pub(crate) id: u64,
    pub(crate) title: String,
    /// Where its results go.
    pub(crate) results: PathBuf,
    /// A form is being filled: the Word files it made are looked for when
    /// it is done, and shown.
    pub(crate) form: bool,
    pub(crate) files: Vec<PathBuf>,
    pub(crate) sent_at: SystemTime,
    pub(crate) stage: Stage,
    pub(crate) steps: u32,
    pub(crate) last: String,
    pub(crate) since: Instant,
    /// The last word from the relay or the agent.
    pub(crate) heard: Instant,
    /// What the agent said it will draw (`vector.plan`), each ticked once a
    /// layer or group of that name is made.
    pub(crate) plan: Vec<(String, bool)>,
    /// A vector redraw: no saved skill is offered or learnt for it (a skill
    /// replays the coordinates of another picture).
    pub(crate) redraw: bool,
    /// A guided redraw's stage, regions drawn and in all (from the `next`
    /// its answers carry).
    pub(crate) progress: Option<(String, u64, u64)>,
    /// Review rounds so far, and what the last one found.
    pub(crate) rounds: u32,
    pub(crate) faults: Vec<String>,
    /// The conversation the relay began for it in Antigravity.
    pub(crate) conversation: Option<String>,
    /// The redraw sheet it draws on, as its commands last named it.
    pub(crate) sheet: Option<u32>,
    /// Word for its conversation, sent on by the relay.
    pub(crate) words: VecDeque<String>,
    /// Nudges sent when it stopped short, the last one's time, and when its
    /// transcript was last looked at.
    pub(crate) nudges: u32,
    pub(crate) nudged: Option<Instant>,
    pub(crate) looked: Option<Instant>,
    /// The person's verdict on the window: «Đạt» (true) or «Soát thêm».
    pub(crate) verdict: Option<bool>,
    /// The agent began its task for it (`iai_task_begin` reached the
    /// window): an end heard before, with no step done, is an earlier
    /// task's.
    pub(crate) begun: bool,
}

/// What an agent that stopped short is told (plan M1.5.5).
fn nudge_words(u: &Under) -> String {
    if u.redraw {
        let doc = u
            .sheet
            .map_or_else(String::new, |d| format!(" {{\"doc\": {d}}}"));
        let left = u
            .progress
            .as_ref()
            .map_or_else(String::new, |(stage, done, all)| {
                format!(" (đã vẽ {done}/{all} vùng, chặng {stage})")
            });
        format!(
            "iAi: việc vẽ lại CHƯA XONG{left}. Đừng dừng: gọi vector.next{doc} rồi làm đúng các \
             lời gọi nó đưa, tới khi nó báo stage \"end\"; xong thì iai_task_end."
        )
    } else {
        "iAi: việc chưa kết thúc. Làm nốt phần còn lại, kiểm bằng iai_render_preview rồi gọi \
         iai_task_end (\"done\", hoặc \"failed\" kèm lý do)."
            .to_string()
    }
}

/// A guided redraw's progress in the person's words.
fn progress_words(stage: &str, done: u64, all: u64, rounds: u32) -> String {
    let doing = match stage {
        "cut" => "đang tách vùng".to_string(),
        "draw" => "đang vẽ".to_string(),
        "review" => format!("đang soát vòng {}", rounds + 1),
        "fix" => format!("đang sửa lỗi vòng {rounds}"),
        "save" => "đang lưu file".to_string(),
        "end" => "đã xong các bước".to_string(),
        other => other.to_string(),
    };
    if all == 0 {
        doing
    } else {
        format!("Đã vẽ {done}/{all} vùng · {doing}")
    }
}

/// What an answer says of a guided redraw, knowing what was known before
/// (`was`): its stage, regions drawn and in all. `vector.next`'s own answer
/// says all three; the short `next` any answer on the sheet carries says
/// the stage and how many are left; `vector.regions` how many there are.
fn progress_of(result: &Value, was: Option<&(String, u64, u64)>) -> Option<(String, u64, u64)> {
    let r = result.get("result").unwrap_or(result);
    if let (Some(stage), Some(regions)) = (
        r.get("stage").and_then(Value::as_str),
        r.get("regions").and_then(Value::as_u64),
    ) {
        let done = r.get("done").and_then(Value::as_u64).unwrap_or(0);
        return Some((stage.to_string(), done, regions));
    }
    if let Some(count) = r.get("count").and_then(Value::as_u64)
        && r.get("kinds").is_some()
    {
        return Some(("draw".to_string(), 0, count));
    }
    let n = r.get("next")?;
    let stage = n.get("stage")?.as_str()?.to_string();
    let left = n.get("left").and_then(Value::as_u64).unwrap_or(0);
    let all = was.map_or(left, |w| w.2.max(left));
    Some((stage, all - left, all))
}

/// The name a drawing command gives what it makes (`name`, or text_arc's
/// words), for the plan's ticks and the "vừa làm" line.
fn drawn_name(command: &str, args: &Value) -> Option<String> {
    if !command.starts_with("vector.") {
        return None;
    }
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    match command {
        "vector.text_arc" => s("name").or_else(|| s("text")),
        "vector.draw" | "vector.clone" | "vector.build" => s("group").or_else(|| s("name")),
        "vector.outlined" | "vector.repeat" | "vector.place_art" | "vector.keep" => s("name"),
        _ => None,
    }
}

/// Tick the plan's item `name` matches: the item itself, or one that
/// starts with it or it with the item ("Bông lúa trái 3" ticks "Bông lúa
/// trái"), case aside.
fn tick(plan: &mut [(String, bool)], name: &str) {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return;
    }
    let hit = |item: &str| {
        let i = item.trim().to_lowercase();
        i == n || n.starts_with(&i) || i.starts_with(&n)
    };
    if let Some(slot) = plan.iter_mut().find(|(item, done)| !*done && hit(item)) {
        slot.1 = true;
    }
}

/// "Nhờ AI làm"'s state in the app (the folder of photos chosen is the
/// app's, shared with "Việc nhanh").
#[derive(Default)]
pub(crate) struct Errands {
    pub(crate) open: bool,
    next: u64,
    waiting: VecDeque<Errand>,
    pub(crate) under: Option<Under>,
    relay_seen: Option<Instant>,
    /// What the person granted agents: the folders errands were about (to
    /// read) and their results' folders (to write).
    granted: Grants,
    stopped_until: Option<Instant>,
    launched: bool,
    /// Antigravity's setup as last read, and when.
    setup: Option<(Instant, AntigravityState)>,
    connect_note: Option<String>,
    /// Claude and ChatGPT as last read (with Antigravity's setup).
    assistants: Vec<crate::ui::AssistantView>,
    assistant_note: Option<String>,
    /// The job asked for from elsewhere, counted (see [`ErrandView::preset`]).
    preset: Option<(u64, ErrandJob)>,
}

/// Online AI may draw this errand's hard cases (a photo to edit is all
/// online AI's).
fn online(form: &ErrandForm) -> bool {
    // A redraw has small illustrations drawn anew by image-generator and
    // placed with vector.place_art (plan 08/11, 8.1): it reads their folder.
    form.job.on_open_photo()
        || form.job == ErrandJob::Vectorize
        || (form.online && form.job.online_ok())
}

/// An errand ready for the relay: what is asked, the folders it reads and
/// writes, where its results go.
struct Queued {
    title: String,
    prompt: String,
    read: Vec<PathBuf>,
    write: PathBuf,
    results: PathBuf,
    /// A form is filled (see [`Under::form`]).
    form: bool,
    /// A vector redraw (see [`Under::redraw`]).
    redraw: bool,
}

/// The photo "Sửa ảnh đang mở" works on (or the picture "Vẽ lại thành
/// vector" redraws).
pub(crate) struct Photo {
    /// Its tab's document in the window.
    pub(crate) doc: u32,
    pub(crate) title: String,
    /// The copy sent to the AI: the tab as it looked when the person sent it
    /// (none for a vector redraw: nothing is sent).
    pub(crate) sent: PathBuf,
    /// Where the AI's picture is kept, in the results' folder; for a vector
    /// redraw, the name its SVG and PDF take (no ending).
    pub(crate) keep: PathBuf,
    /// The frame nearest the photo's that the image generator draws.
    pub(crate) aspect: &'static str,
}

/// The image generator's frame nearest `width` × `height`.
pub(crate) fn aspect(width: u32, height: u32) -> &'static str {
    const FRAMES: [(&str, f64); 9] = [
        ("1:1", 1.0),
        ("2:3", 2.0 / 3.0),
        ("3:2", 1.5),
        ("3:4", 0.75),
        ("4:3", 4.0 / 3.0),
        ("4:5", 0.8),
        ("5:4", 1.25),
        ("9:16", 0.5625),
        ("16:9", 16.0 / 9.0),
    ];
    let ratio = f64::from(width.max(1)) / f64::from(height.max(1));
    FRAMES
        .iter()
        .min_by(|a, b| {
            let off = |f: f64| (ratio.ln() - f.ln()).abs();
            off(a.1).total_cmp(&off(b.1))
        })
        .map_or("1:1", |f| f.0)
}

/// The clothes online AI is to put on, in the agent's words; none to keep
/// them.
fn shirt(form: &ErrandForm) -> Option<&'static str> {
    if !online(form) || !matches!(form.job, ErrandJob::IdPhotos | ErrandJob::DressIdPhoto) {
        return None;
    }
    match form.shirt.as_str() {
        "white_shirt" => Some(WHITE_SHIRT),
        "vest" => Some("áo vest đen, bên trong sơ mi trắng"),
        "ao_dai" => Some("áo dài trắng truyền thống"),
        // "Thay áo AI" always changes them: a white shirt unless told.
        _ if form.job == ErrandJob::DressIdPhoto => Some(WHITE_SHIRT),
        _ => None,
    }
}

const WHITE_SHIRT: &str = "áo sơ mi trắng cổ bẻ, cài cúc, phẳng phiu";

/// The job as one line, for the agent and the conversation's title.
fn job_line(form: &ErrandForm) -> String {
    let backdrop = if form.backdrop == "blue" {
        "xanh"
    } else {
        "trắng"
    };
    let dressed = shirt(form)
        .map(|s| format!(" Mọi người mặc {s} (trừ khi lời dặn nói khác)."))
        .unwrap_or_default();
    match form.job {
        ErrandJob::IdCards => "In căn cước của khách lên giấy A4.".to_string(),
        ErrandJob::FillForm => "Điền giấy tờ theo mẫu cho khách.".to_string(),
        ErrandJob::IdPhotos => format!(
            "Làm ảnh thẻ {} nền {backdrop} cho từng người, mỗi người {} tấm (trừ khi lời dặn \
             nói khác), xếp lên giấy ảnh {}.{dressed}",
            form.size, form.copies, form.paper
        ),
        ErrandJob::DressIdPhoto => format!(
            "Thay áo cho người trong ảnh đang mở trong iAi: mặc {}.",
            shirt(form).unwrap_or(WHITE_SHIRT)
        ),
        ErrandJob::ScanCleanup => {
            "Làm sạch các ảnh chụp giấy tờ, văn bản cho rõ chữ, trắng nền để in.".to_string()
        }
        ErrandJob::EditPhoto => format!(
            "Sửa ảnh đang mở trong iAi bằng AI vẽ, theo lời dặn: {}",
            form.note.trim().chars().take(MAX_NOTE).collect::<String>()
        ),
        ErrandJob::Vectorize => "Vẽ lại hình đang mở trong iAi thành vector (hoa văn, logo…), \
                                 sát bản gốc nhất có thể, rồi lưu SVG và PDF."
            .to_string(),
        ErrandJob::Other => form.note.trim().chars().take(MAX_NOTE).collect(),
    }
}

/// How the photo open in the window is edited: drawn anew, back as a new
/// layer of its tab, a copy kept in the results' folder.
fn photo_steps(photo: &Photo) -> String {
    format!(
        "\
Ảnh gửi AI: {sent} (bản chụp tab «{title}» lúc người dùng bấm gửi)
Tab gốc trong iAi: doc {doc}

Cách làm:
1. Gọi invoke_subagent với TypeName \"image-generator\". Trong Prompt: đường dẫn ảnh gửi AI ở trên \
(để nó đưa vào ImagePaths), lời dặn ở dòng «Việc», và dặn giữ nguyên mọi thứ khác — khuôn mặt, \
tóc, dáng người, bố cục, góc chụp, vị trí và cỡ các vật; khung {aspect}; không thêm chữ.
2. Đặt ảnh vẽ xong thành LỚP MỚI trong tab gốc: iai_layer_place với {{\"doc\": {doc}, \"from\": \
{{\"path\": \"<đường dẫn ảnh vẽ xong>\"}}, \"fit\": \"cover\", \"name\": \"AI: <vài chữ về việc đã \
sửa>\"}}. Không sửa, không xóa, không gộp các lớp khác, không làm phẳng ảnh, không mở tab mới cho \
việc này. iAi báo người dùng đang thao tác (Busy) thì chờ vài giây rồi gọi lại.
3. Lưu một bản ảnh vẽ xong vào thư mục kết quả: iai_file_open ảnh đó, rồi iai_command_run \
file.export {{\"doc\": <số tab vừa mở>, \"path\": \"{keep}\"}}, rồi doc.close {{\"doc\": <số đó>, \
\"discard\": true}}.
4. Kiểm bằng iai_render_preview {{\"doc\": {doc}}}, rồi gọi iai_task_end.
- Câu trả lời cuối: đã sửa gì, lớp mới tên gì, file lưu ở đâu. Nhắc người dùng có thể vẽ mặt nạ \
(mask) trên lớp mới để giữ lại phần nào của ảnh gốc, và so khuôn mặt trước khi in.
",
        sent = photo.sent.display(),
        title = photo.title,
        doc = photo.doc,
        aspect = photo.aspect,
        keep = photo.keep.display(),
    )
}

/// "Thay áo AI" on the photo open in the window: the AI draws it once
/// with other clothes, and the drawing comes back as one new layer, as Ai
/// Image Studio's do; the person fits it and masks the clothes in by hand.
fn dress_steps(photo: &Photo, form: &ErrandForm) -> String {
    let clothes = shirt(form).unwrap_or(WHITE_SHIRT);
    format!(
        "Ảnh gửi AI: {sent} (bản chụp tab «{title}» lúc người dùng bấm gửi)
Tab gốc trong iAi: doc {doc}

Cách làm (đúng 3 bước, làm liền, không thêm bước nào khác):
1. Gọi invoke_subagent với TypeName \"image-generator\". Trong Prompt: đường dẫn ảnh gửi AI ở trên (để nó đưa vào ImagePaths) và dặn đúng như sau: «Thay áo cho người trong ảnh: mặc {clothes}. Giữ nguyên khuôn mặt, tóc, đầu, dáng người, nền, khung hình và bố cục như ảnh gửi. Khung {aspect}. Không thêm chữ.» Chờ nó vẽ xong.
2. Đặt ảnh vẽ xong thành MỘT LỚP MỚI trong tab gốc: iai_layer_place với {{\"doc\": {doc}, \"from\": {{\"path\": \"<đường dẫn ảnh vẽ xong>\"}}, \"fit\": \"cover\", \"name\": \"AI: Thay áo\"}}. Không sửa, không xóa, không gộp các lớp khác, không mở tab mới, không chạy kỹ năng đã lưu. iAi báo Busy thì chờ 5 giây rồi gọi lại.
3. Gọi iai_task_end. Không kiểm lại, không nhờ vẽ lại: người dùng tự chỉnh, tự che mặt nạ phần áo.
- Câu trả lời cuối: một câu — đã thêm lớp «AI: Thay áo»; nhắc người dùng tô mặt nạ trên lớp đó để chỉ giữ phần áo.
",
        sent = photo.sent.display(),
        title = photo.title,
        doc = photo.doc,
        aspect = photo.aspect,
    )
}

/// "Vẽ lại thành vector" on the picture open in the window: the agent
/// redraws it object by object, as a person would: it cuts the picture into
/// numbered objects, plans what each is and how to draw it, draws them back
/// to front (true shapes, smooth curves, copies of what repeats, real text
/// along a circle), looks closely after each, and saves an SVG and a PDF.
/// The person watches the layers come and the plan ticked off.
fn vector_steps(photo: &Photo) -> String {
    // In English: the agent reads drawing terms (outline, stroke, fill,
    // stacking order, boolean operations) more exactly in English. Layer
    // names and the answer to the user stay Vietnamese.
    format!(
        "iAi tab: doc {doc} («{title}»)
Result files: {keep}.svg and {keep}.pdf

TASK: redraw this picture as clean, editable vectors, the way a professional graphic designer \
would rebuild it in Illustrator or CorelDRAW. Work object by object, slowly; the user is watching \
the layers appear. Never trace the whole picture in one go, and never follow the jagged pixels: \
jaggies and JPEG noise are defects of the picture — the real edges are straight lines, circles \
and smooth curves.

THINK LIKE A DESIGNER FIRST. For every part of the picture, decide how the original artist \
constructed it, then rebuild it the same way:
1. OUTLINED ART (patches of colour separated by a dark outline of one colour and width: bamboo \
shoots, petals, leaves, scales, cartoon shapes, letters with a contour). A designer draws this as \
a STACK OF SEPARATE CLOSED SHAPES, each with its own FILL and its own STROKE, the front ones \
overlapping the back ones, and each back shape drawn whole (its hidden part continues under the \
shapes in front). It is NEVER one flat block of colour with the outline drawn as a separate \
layer on top. Use vector.outlined for it — always. vector.draw refuses outlined art.
2. GEOMETRY (circles, rings, ellipses, regular polygons, stars, gears, rounded rectangles, \
straight bands). A designer constructs these from measurements, not by tracing: get the \
measures with vector.fit, round them to clean values (centre, radius, angle, number of teeth), \
and build the shape with vector.build. A rainbow is a few bands of one centre, one colour each: vector.build \"arc\" (r = outer radius, inner, angleDeg 180, sweepDeg 180 for one over the top). A row of plain stars or dots: build ONE with vector.build \"star\" / \"circle\", then vector.grid or vector.clone for the others — never trace them (a star WITH A FACE is an illustration: 8). A star with light on it: the star built, then vector.gradient on it.
3. COMPOUND SHAPES are made from simple ones with boolean operations: overlap simple shapes \
built with vector.build, then vector.shaping (\"weld\" = union, \"trim\" = bottom shape minus the \
ones above, \"intersect\" = the common part). A crescent = circle trimmed by a circle; a drop = \
circle welded with a triangle. Delete the cutting shapes after a trim (layer.delete). Other \
path tools: vector.contour (parallel outlines outward or inward: a sticker's white border, \
letters outlined in two colours, an inner frame), vector.outline_to_object (a stroke turned into \
a filled shape, for cutters), vector.combine (several shapes as one path, overlaps become holes), \
vector.break_apart (one path into its pieces), vector.knife (cut a shape in two along a line), \
vector.round_corners (fillet every corner of any shape), vector.blend (shapes stepping from one \
into another), vector.extrude (a 3D side under letters or a badge), vector.grid (a pattern of \
copies in rows and columns), layer.distribute with \"gaps\": true (equal spaces between things), \
vector.envelope (bend a shape or lettering: arch, bulge, squeeze, wave, flag, arc_top, \
arc_bottom, taper — curved banners, arched titles).
4. REPEATS: vector.repeats {{\"doc\": {doc}}} (same \"colors\" as vector.objects) lists the motifs \
the picture repeats and how they are laid out; draw the first of each set carefully, then \
vector.repeat (\"round\": evenly around its centre — petals, spokes, rays), vector.grid \
(\"grid\") or vector.clone (onto the other objects of the set).
5. FREE-FORM SHAPES (a ribbon, a leaf without outline): vector.draw with \"as\": \"curve\" — \
smooth, few nodes. Default smoothing is right; for a small or rough picture give \"smoothness\": 8. \
Do not lower \"cornerAngle\".
6. LIGHT AND SHADE — USE GRADIENTS. Wherever the colour of one shape changes smoothly (light on a ball, a sky, a shiny button, a rainbow-coloured glow, a sun's rays fading out), it is ONE shape with a gradient, never a stack of flat bands or patches of slightly different colours. A logo's letters or hand lettering that vector.match_font finds no font like (best score under 0.5): vector.lettering {{\"doc\": {doc}, \"box\", \"text\", \"gradient\": true when shaded}} draws them as clean outlines (the only way letters become shapes). Gold or metallic LETTERS: set them with vector.text_line, then vector.gradient on that text layer, from the letters' top to their foot: the words stay editable text. A gradient in the picture → vector.gradient on the layer (from / to along \
the light; colours are read off the picture when you leave them out). A glow, neon or halo → \
vector.glow on the shape (colour, size: how far the light reaches; it fades smoothly by \
itself); light inside a shape (a lit button, an inner shadow in a dark colour) → vector.glow with \
\"inner\": true. A shadow cast by a shape (sticker, raised button, 3D lettering) → vector.shadow \
(offset, blur, opacity). A shape fading out (a reflection, a shine) → vector.fade. Soft shading \
in several colours (a sphere, a drop of water, a petal, a glossy button) → vector.freeform \
{{\"layer\", \"points\": [{{\"x\", \"y\"}} where each colour is strongest; colours are read off the \
picture], \"reach\"}}. Do not ignore \
the lighting: compare it in vector.look.
7. TEXT is real, editable text, never outlines (see step 4 below). Read it from the ORIGINAL.
8. ILLUSTRATIONS — anything drawn with detail, big or small: people, animals, flowers, leaves, grass, trees, cartoon characters and objects (a book, a ruler with faces, a bee), a star or sun with a face, and the small ones by an exercise's title (a bee, a bear's or a cat's head, a smiling flower, a carrot). A designer never rebuilds these node by node: they get a picture of it and place it. Do the same, ALWAYS, following the rule about the image assistant at the end: (a) vector.art_sample {{\"doc\": {doc}, \"box\": its box on the original, \"name\": \"Cô giáo\", \"folder\": \"{results}\"}} cuts it out enlarged and answers the exact prompt, key colour and frame; (b) invoke image-generator with that prompt word for word (the sample path in ImagePaths); (c) run its \"then\" call, vector.place_art, with \"path\" = the picture made. Look at the result: the same thing, pose and main colours as the original? If not, generate once more. Its \"rimClean\" and \"sharpEnough\" say whether to: a JPG is as good as a PNG. ONE failed picture is never a reason to stop generating the others. The same illustration repeated (six stars with faces): generate it ONCE and place_art the same picture into every box. If the assistant may not be used, fails twice or is out of quota: vector.keep {{\"doc\": {doc}, \"box\", \"name\"}} keeps that part of the original as it is. NEVER build an illustration from circles, ellipses, boxes, curves or traced blobs: it comes out unrecognisable.
PHOTOS of the customer's own food, products, shop or people: never redrawn and never generated (a model would serve another dish): vector.keep {{\"doc\": {doc}, \"box\", \"name\": what it shows}}; words printed over a photo (a price on a dish): add \"removeText\": true, then set each of the \"words\" boxes it answers with vector.text_line. Frames, backgrounds, bands, rules, tables, geometry, flat icons of few colours and text are ALWAYS vectors.
NEVER use vector.trace in colour to redraw a part: on this sheet iAi refuses it. Each part is built (geometry), drawn (outlined / free-form), or placed (illustration).

STEPS (call commands with iai_command_run; if iAi answers Busy, wait 5 s and call again):
0. If the customer gave a PDF or SVG (it often holds the vectors already), try vector.import \
{{\"path\": <its path>, \"page\": 1}} first. If clean vector layers come out, only touch them up, \
turn outlined text into real text if the customer needs to edit it (text.add at the same place \
and sizePx, with the line's fontFamily, bold and italic as vector.import gives them, then delete \
the «Chữ: …» layer), keep the photos it took out (group «Ảnh trong file»), and save. If it is \
only a scanned image, redraw as \
below.
1. Look: iai_render_preview {{\"doc\": {doc}}}. A sign or page photographed at a slant (its \
edges not square): straighten the photo's own tab first (doc.list; image.perspective_crop with \
its four corners and its size in mm), then vector.sheet on it and go on with the new sheet.
2. CUT INTO REGIONS: vector.regions {{\"doc\": {doc}, \"folder\": \"{results}\"}}. Its answer is the \
picture with every region boxed and numbered by kind (green: lines of words; blue: frames, rules, \
ruled grids; orange: flat shapes; red: illustrations). Look at it closely and put it right with \
vector.regions_edit {{\"doc\": {doc}, \"edits\": [...]}}: a photo of the customer's own food or \
product is \"photo\"; a flat icon of one or two colours read as an illustration is \"graphic\"; a \
part missed gets a region of its own (\"box\" and \"kind\"); name each illustration (\"name\": \
\"Chú ong\"). vector.objects {{\"doc\": {doc}}} numbers the objects when a shape's vector.fit \
needs them.
3. Plan, by the regions: the groups you will draw, named IN VIETNAMESE («Khung bảng», «Chữ bài \
đọc», «Ngôi sao mặt cười», «Lưới ô ly»…), BACK TO FRONT (background and large shapes first, \
frames, illustrations, words last): vector.plan {{\"items\": [...]}}; give each call its \
\"group\" from that list.
4. DRAW, LED BY THE APP: vector.next {{\"doc\": {doc}}} says the stage and the calls to make now, \
in order, with the rules for them; make them, filling in what only you know (the words read on \
the picture with every Vietnamese mark, what an illustration shows, a name), then call \
vector.next again. Every answer on the sheet carries a short \"next\" too. Fonts: \
vector.match_font {{\"doc\": {doc}, \"box\": the LONGEST line of a look, \"text\": its words}} \
answers the installed fonts most like it; give the first to vector.text_line for every line \
that looks alike (or \"font\": \"auto\" for a line of its own look). How each kind is drawn:
   - Outlined art: vector.outlined {{\"line\": <the outline object>, \"cells\": [the patches of \
this one thing — e.g. one bamboo shoot], \"name\": \"Búp măng\", \"pieceName\": \"Bẹ\"}}. Each \
piece becomes one filled and stroked layer, back to front. Check it with vector.look; where a \
piece is stacked wrongly (overlaps with sure=false are guesses), edit.undo and call it again \
with \"front\": [[front piece, back piece], …].
   - Geometry: vector.fit {{\"objects\": [..]}} → shapes with a score of 0.9 or more → \
vector.build {{\"kind\": \"circle\" / \"ring\" / \"ellipse\" / \"rect\" / \"polygon\" / \"star\" / \
\"gear\", \"cx\", \"cy\", measures (gear: r = outer, inner = root, sides = teeth, top, base, hole, \
angleDeg; a fitted roundRect: \"rect\" with w, h, corner = r, angleDeg), \"fill\", \"stroke\", \"strokeWidth\", \"name\", \"group\"}}. A fitted triangle: vector.draw {{\"as\": \"triangle\"}}. A thin round frame: vector.fit on all its pieces gives a ring → vector.build \
\"ring\" with r, width and stroke colour: one whole circle. FRAMES, RULES AND RULED GRIDS (a box drawn with a line round a title or a word, a dotted line to write on, an exercise book's ô ly): run vector.frames {{\"doc\": {doc}}} ONCE and, for each frame, rule and grid it lists, run its \"build\" call as it is, with a \"name\" (and \"group\"): its colour, line width, solid / dashed / dotted and corner are measured off the picture — never pick a frame's colour or kind by eye (an orange dashed frame is not a black solid one). A frame it did not find: vector.fit on its pieces, then vector.build \"rect\" with \"dash\": [dash, gap] as measured ([1, gap] for dots). Draw two frames separately.
   - Free-form: vector.draw {{\"objects\": [..], \"as\": \"curve\", \"name\": ..}}.
   - Repeats: draw the clearest one with vector.draw or vector.outlined (\"group\": e.g. \"Bông \
lúa\", \"name\": \"Bông lúa 1\"), then vector.clone {{\"layer\": <its layer>, \"from\": <its \
number>, \"to\": [the numbers like it], \"name\": \"Bông lúa\"}}; delete a copy scoring under 0.8 \
(layer.delete) and draw that one itself. Around a centre: vector.repeat {{\"layer\", \"count\", \
\"cx\", \"cy\", \"name\"}}.
   - Text: read it yourself from the picture, with every Vietnamese accent. Text on a circle: \
vector.fit {{\"objects\": [the letters]}} gives \"arc\" → vector.text_arc {{\"text\", \"font\": the \
closest font (Arial, Arial Black, Tahoma, Verdana, Times New Roman…), \"bold\", \"color\", \"cx\", \
\"cy\", \"r\", \"fromDeg\", \"toDeg\" from arc, \"capHeight\": arc.thickness}}: ONE editable text \
layer on the circle. Adjust it with text.fit_to_path {{\"layer\", \"start\" (0..1 round the \
circle), \"offset\" (lift), \"flip\"}}. Text along any other curve: text.add, then \
text.fit_to_path {{\"layer\": <text>, \"path\": <a vector layer drawn along the curve>}}, and hide \
that guide layer. Straight text: \
vector.text_lines {{\"doc\": {doc}}} finds the lines (bounds); for each, vector.text_line {{\"doc\": {doc}, \"box\": its bounds, \"text\": the words you read, every Vietnamese mark, \"font\"}}: iAi measures the ink and sets size, width, place, colour and boldness itself — never guess sizes or places by eye. A line in several colours (\"Bài 1: Điền tr / ch vào…\") is found as several lines side by side: give ONE box around them all and \"runs\": [{{\"text\": \"Bài 1: Điền \"}}, {{\"text\": \"tr / ch\"}}, …] (colours read by iAi). Choose the font by the letters' look, among those on this computer: round (Quicksand or Nunito when installed, else Segoe UI), plain (Arial, Segoe UI, Tahoma), with feet (Times New Roman, Cambria), condensed (Arial Narrow, Bahnschrift). When it answers \"warn\", the words or the box are wrong: fix and set it again.
   - Posters, price lists, signboards (much text, frames, tables, photos): rebuild the layout, do \
not trace it. Text as above; a table or price list with vector.table (cells' text, column \
shares, rules, header and stripe fills: every cell a real text layer); frames, rules and grids \
from vector.frames' build calls; a coloured background is a rectangle at the bottom. \
Read every number twice against the picture: a wrong price is the worst mistake. When the text \
is in, run vector.check_text {{\"doc\": {doc}}}: the machine reads the picture back under each \
line; look yourself at every line in its \"worst\" (read surely, found different) and fix what \
is really wrong; the \"unchecked\" ones it could not read, so look at those by eye. Photos (food, \
products, people) are kept with vector.keep (rule 8), one call each. A logo on it is redrawn as \
above.
   - After every big item (or a few small ones): vector.look {{\"doc\": {doc}, \"rect\": the area \
around it, enlarged}} then iai_render_preview {{\"doc\": <look tab>}}: the original on the left, \
your drawing on the right. Compare shape, colour, stroke width, light and position closely; if \
it is not right, edit.undo (or layer.delete) and draw it another way. Close the look tab \
afterwards.
5. Whole page: vector.look {{\"doc\": {doc}}}, look, close. Find what is missing, text off its \
place, layers in the wrong order, lighting left out.
5a. This tab is an A4 sheet: the original is the layer «Ảnh gốc (vẽ lại)» on the left; whatever you draw by the picture's coordinates moves AT ONCE to the same place on the right, into the group «Bản vector» (the user watches it grow). So always give coordinates on the picture, as the commands answer them; never place anything on the right yourself, never move «Ảnh gốc (vẽ lại)».
5b. REVIEW, when vector.next says \"review\": vector.review_pack {{\"doc\": {doc}}} shows the regions \
most likely wrong, the original beside the drawing at full size. Be a strict reviewer who did \
not draw it (do not defend the work): missing parts, wrong colour, size or place, a word read \
wrong, a frame of the wrong kind, an illustration unlike the original. Answer with \
vector.review {{\"doc\": {doc}, \"faults\": [{{\"region\": n, \"what\": in Vietnamese, \"severe\": \
true when a customer would see it at once}}], \"verdict\": \"ok\" or \"fix\"}}; the drawing \
waits until you do. Then fix every fault (vector.next says \"fix\") and review again; at most 4 \
rounds. vector.check and vector.check_text help find faults.
6. Save, when vector.next says \"save\": vector.save {{\"doc\": {doc}, \"path\": \"{keep}.svg\"}}, then \
vector.save {{\"doc\": {doc}, \"path\": \"{keep}.pdf\"}}. For a print shop that asks for EPS, also \
\"{keep}.eps\" with \"cmyk\": true. A drawing not finished is written as «…-chua-dat»: say so. \
Never delete or change the picture layer; never overwrite the original file.
7. End with iai_task_end and the status vector.next gives: \"done\" is refused while regions are \
left, no review passed or the drawing changed since it was saved; then end \"failed\" and say \
what is left. Never say «100 %».
- A black-and-white symmetric ornament (low looks scores, clearly symmetric): it may be drawn \
with vector.trace {{\"doc\": {doc}, \"rect\": around it, \"mode\": \"ink\", \"mirror\": {{\"axis\": \
\"vertical\", \"at\": <axis>}}, \"into\": <group>}} so both halves match exactly.
- Final answer TO THE USER IN VIETNAMESE, plain words: the report vector.next gives at the end, \
as it is (what is drawn, what is kept as a picture, the review rounds and what is still not like \
the original, the files), then the fonts used. If the picture's long side is \
under 1000 pixels, say that enlarging it first gives a better result. Tell the user the page \
shows the original on the left and the drawing on the right (a before / after picture); menu \
Hiệu ứng thiết kế ▸ «Chỉ giữ bản vector» cuts it back to the drawing alone, and that the logo must be the customer's own or one \
they may use (logo phải là của khách hoặc khách được phép dùng).
",
        doc = photo.doc,
        title = photo.title,
        keep = photo.keep.display(),
        results = photo
            .keep
            .parent()
            .map_or_else(String::new, |d| d.display().to_string()),
    )
}

/// How the job is done, when no saved skill does it.
fn job_steps(form: &ErrandForm) -> String {
    match form.job {
        ErrandJob::IdCards => "\
1. Xem mọi ảnh bằng iai_file_contact_sheet. Phân ra: mặt trước, mặt sau thẻ căn cước chụp bằng \
máy ảnh (thường nghiêng, có nền bàn); ảnh chụp màn hình căn cước điện tử (VNeID) trên điện \
thoại; ảnh nào của ai (ảnh gửi cùng lúc thường có tên file bắt đầu bằng cùng một dãy số; ảnh nhỏ \
khó đọc thì xem lại riêng bằng iai_file_contact_sheet với cellPx lớn để đọc họ tên, đừng đoán). \
Bỏ qua ảnh không phải căn cước.
2. Xếp bằng print.card_sheet: mỗi thẻ một hàng gồm mặt trước và mặt sau; ảnh chụp màn hình căn \
cước điện tử là một hàng riêng, xoay nằm ngang, không cắt. Lệnh tự tìm bốn góc thẻ chụp nghiêng \
và cắt thẳng đúng cỡ thật; mục nào báo «unsure» thì xem ảnh đó rồi đưa «corners».
3. Xuất PDF «can_cuoc.pdf» vào thư mục kết quả."
            .to_string(),
        ErrandJob::IdPhotos => match shirt(form) {
            None => format!(
                "\
1. Xem ảnh bằng iai_file_contact_sheet; mỗi ảnh chân dung là một người (bỏ qua ảnh căn cước, \
giấy tờ).
2. Làm bằng id_photo.batch: cỡ {}, nền {}, giấy {}, mỗi người đúng số tấm. Người dùng dặn nhiều cỡ (vd. mỗi người 3 tấm 3x4 và 1 tấm 4x6): MỘT lần id_photo.batch với «extra» [{{\"size\": \"4x6\", \"copies\": 1}}] và bỏ «paper» (tự xếp chung giấy 13x18) — không chạy riêng từng cỡ, để sửa một người là sửa mọi tấm của họ.
3. Để tờ in mở trong iAi cho người dùng xem, sửa, in; chỉ xuất PDF khi được dặn. Ai không thấy rõ mặt thì nói ở câu trả lời cuối.",
                form.size, form.backdrop, form.paper
            ),
            Some(clothes) => format!(
                "\
1. Xem ảnh bằng iai_file_contact_sheet; mỗi ảnh chân dung là một người (bỏ qua ảnh căn cước, \
giấy tờ).
2. Mỗi ảnh chân dung: nhờ image-generator mặc {clothes}, khung 3:4, nền trơn sáng.
3. Làm bằng id_photo.batch trên các ẢNH ĐÃ THAY ÁO (không phải ảnh gốc): cỡ {}, nền {}, giấy {}, \
mỗi người đúng số tấm (nhiều cỡ: một lần, dùng «extra»). Nếu chạy kỹ năng đã lưu thì cũng đưa ảnh đã thay áo vào thay ảnh gốc.
4. Để tờ in mở trong iAi cho người dùng xem, sửa, in; chỉ xuất PDF khi được dặn. Ai không thấy rõ mặt thì nói ở câu trả lời cuối.",
                form.size, form.backdrop, form.paper
            ),
        },
        ErrandJob::ScanCleanup => "\
1. Xem ảnh bằng iai_file_contact_sheet; chỉ làm những ảnh chụp giấy tờ, văn bản.
2. Mỗi ảnh: mở, trang chụp nghiêng thì cắt thẳng bằng image.perspective_crop, làm sạch bằng \
image.scan_cleanup, lưu JPG cùng tên vào thư mục kết quả."
            .to_string(),
        ErrandJob::FillForm
        | ErrandJob::DressIdPhoto
        | ErrandJob::EditPhoto
        | ErrandJob::Vectorize
        | ErrandJob::Other => String::new(),
    }
}

/// What online AI may do, or that it may not: iAi's own tools come first.
/// `images` is where the drawn pictures land (iAi may read there).
fn ai_rules(form: &ErrandForm, images: Option<&Path>) -> String {
    let (true, Some(images)) = (online(form), images) else {
        let keep = if form.job == ErrandJob::Vectorize {
            " Hình minh họa (mục 8) thì giữ ảnh gốc bằng vector.keep."
        } else {
            ""
        };
        return format!(
            "- Không dùng trợ lý vẽ ảnh (image-generator, generate_image): mọi việc ảnh làm \
             bằng công cụ iai.{keep}"
        );
    };
    if form.job == ErrandJob::Vectorize {
        return format!(
            "- Trợ lý vẽ ảnh (invoke_subagent với TypeName \"image-generator\") ĐƯỢC dùng cho MỌI hình minh họa (người, con vật, hoa lá cỏ cây, đồ vật kiểu tranh, nhân vật, ngôi sao có mặt…; mục 8), kể cả hình nhỏ cỡ biểu tượng đầu bài (con ong, gấu, mèo, bông hoa mặt cười, củ cà rốt): lời dặn dùng ĐÚNG câu Prompt mà vector.art_sample trả về, ảnh mẫu của nó đưa vào ImagePaths. Không dùng cho chữ, khung, nền, hình học, ký hiệu một màu (mũi tên, dấu tích); không dùng cho ảnh chụp món ăn / sản phẩm thật của khách (giữ bằng vector.keep).
- Ảnh vẽ xong nằm trong thư mục {images} (iAi được phép đọc ở đó): đưa thẳng đường dẫn vào lệnh \"then\" (vector.place_art), giữ \"key\" như art_sample báo. Ảnh JPG hay PNG đều được. Nó trả \"rimClean\" trên 6 (viền còn ám màu nền) hoặc báo background_unclear thì sinh lại; \"sharpEnough\": false thì sinh lại to hơn; \"shapeMatch\" dưới 0,5 (khác dáng, khác cỡ) thì sinh lại. Đừng tự nâng \"tolerance\": nó ăn vào hình.
- Mỗi hình nhờ vẽ tối đa 2 lần; vẫn hỏng hoặc báo hết lượt (quota) thì vector.keep giữ nguyên phần ảnh gốc đó (KHÔNG dựng bằng hình cơ bản) và nói lại. Một hình hỏng KHÔNG phải lý do bỏ vẽ các hình khác: hình nào cũng nhờ vẽ, chỉ dừng hẳn khi báo hết lượt.
- Nhờ vẽ các hình cùng lúc (mỗi hình một trợ lý), trong lúc chờ thì làm chữ và khung.",
            images = images.display()
        );
    }
    if form.job.on_open_photo() {
        return format!(
            "\
- Ảnh vẽ xong nằm trong thư mục {images} (iAi được phép đọc ở đó).
- Nhờ vẽ tối đa 2 lần; báo hết lượt (quota) thì dừng và nói lại.
- Không được nói \"giữ nguyên 100%\": mô hình vẽ lại cả ảnh.",
            images = images.display()
        );
    }
    let cases = match shirt(form) {
        Some(clothes) => format!("thay áo ({clothes}), "),
        None => "thay áo, ".to_string(),
    };
    format!(
        "\
- AI online cho ca khó (người dùng đã bật): chỉ dùng cho ảnh thật cần — {cases}xóa chữ hay vật \
che mặt, nền quá rối mà công cụ iai làm không sạch. Ảnh khác làm bằng công cụ iai như thường.
- Cách gọi: invoke_subagent với TypeName \"image-generator\"; trong Prompt đưa đường dẫn ảnh gốc \
(để nó đưa vào ImagePaths) và dặn: giữ nguyên khuôn mặt, tóc, dáng đầu, góc chụp; chỉ đổi phần \
được yêu cầu; không thêm chữ.
- Ảnh vẽ xong nằm trong thư mục {images} (iAi được phép đọc ở đó): mở bằng iai_file_open hoặc đưa \
đường dẫn đó vào lệnh iai, làm tiếp như ảnh thường. MỌI ảnh vẽ xong đều phải lưu một bản vào thư \
mục kết quả (iai_file_open rồi file.export), đừng để nó chỉ nằm trong thư mục của Antigravity.
- Mỗi ảnh nhờ vẽ tối đa 2 lần; báo hết lượt (quota) thì làm bằng công cụ iai và nói lại.
- Câu trả lời cuối: kể rõ ảnh nào do AI vẽ lại và nhắc người dùng so khuôn mặt với ảnh gốc trước \
khi in; không được nói \"giữ nguyên 100%\".",
        images = images.display()
    )
}

/// What the agent is asked for `form` on `folder`: the conversation's
/// title, and the ask in full. `images` is where online AI's pictures land;
/// `photo`, the photo open in the window when that is the job.
pub(crate) fn ask(
    form: &ErrandForm,
    folder: &Path,
    images: Option<&Path>,
    photo: Option<&Photo>,
) -> (String, String) {
    // With nowhere to read its pictures from, online AI is of no use.
    let offline;
    let form = if images.is_none() && form.online {
        offline = ErrandForm {
            online: false,
            ..form.clone()
        };
        &offline
    } else {
        form
    };
    let job = job_line(form);
    let title_job = match form.job {
        ErrandJob::Other => "Việc khác",
        ErrandJob::EditPhoto => "Sửa ảnh",
        ErrandJob::DressIdPhoto => "Thay áo AI",
        ErrandJob::Vectorize => "Vẽ lại vector",
        other => other.label(),
    };
    let about = match photo {
        Some(p) if form.job.on_open_doc() => p.title.clone(),
        _ => folder
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
    };
    let title = format!("iAi · {title_job} · {about}");
    let results = folder.join(RESULTS);
    let steps = match photo {
        Some(p) if form.job == ErrandJob::DressIdPhoto => format!("\n{}", dress_steps(p, form)),
        Some(p) if form.job == ErrandJob::Vectorize => format!("\n{}", vector_steps(p)),
        Some(p) if form.job.on_open_photo() => format!("\n{}", photo_steps(p)),
        _ => {
            let steps = job_steps(form);
            if steps.is_empty() {
                String::new()
            } else {
                format!("\nCách làm gợi ý (khi không có kỹ năng đã lưu làm việc này):\n{steps}\n")
            }
        }
    };
    let note = if matches!(form.job, ErrandJob::Other | ErrandJob::EditPhoto) {
        String::new()
    } else {
        let n: String = form.note.trim().chars().take(MAX_NOTE).collect();
        if n.is_empty() {
            String::new()
        } else {
            format!("\nNgười dùng dặn thêm: {n}\n")
        }
    };
    let prompt = format!(
        "\
Đây là việc người dùng bấm gửi từ nút «Nhờ AI làm» trong app iAi. Họ đang nhìn màn hình iAi, \
không ngồi trả lời câu hỏi, nên đừng hỏi lại: chỗ nào không chắc thì chọn cách hợp lý nhất và \
nói rõ ở câu trả lời cuối.

Việc: {job}
Thư mục ảnh của khách: {folder}
Thư mục kết quả: {results}
{note}
Quy tắc:
- Chỉ dùng các công cụ MCP của máy chủ «iai». Không dùng terminal, không viết chương trình riêng.
- Mở đầu bằng iai_task_begin với request là dòng «Việc» ở trên.{skills}
- Chỉ ghi vào thư mục kết quả. Không sửa, không xóa, không đổi tên ảnh gốc.
- Ảnh mở ra chỉ để xem hay để làm thì đóng lại khi xong (doc.close với discard: true); để lại \
các tab kết quả mở sẵn cho người dùng xem.
- Xong: kiểm bằng iai_render_preview, rồi gọi iai_task_end (status \"done\" khi đã đúng; \
\"failed\" khi không làm được).
- Câu trả lời cuối: vài dòng tiếng Việt, nói đã làm gì, file kết quả ở đâu, chỗ nào người dùng \
cần xem lại.
{ai}
{steps}",
        folder = folder.display(),
        results = results.display(),
        ai = ai_rules(form, images),
        // A saved skill replays another picture's coordinates: not for a redraw.
        skills = if form.job == ErrandJob::Vectorize {
            " Việc này không dùng kỹ năng đã lưu: làm theo các bước dưới."
        } else {
            " Nếu nó gợi ý một kỹ năng đã lưu hợp với việc này thì chạy kỹ năng đó bằng \
             iai_skill_run (xem tham số bằng iai_skill_get)."
        },
    );
    (title, prompt)
}

/// A filled paper's name without the « (2)» a later fill of it gets.
fn paper_of(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match stem.rsplit_once(" (") {
        Some((paper, n))
            if n.strip_suffix(')')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) =>
        {
            paper.to_string()
        }
        _ => stem,
    }
}

/// The Word files written in `dir` since `since`, in the order written:
/// what a form errand filled, each paper once — the last fill of it (the
/// agent fills a paper again for the blanks it left). A file's time is the
/// system clock's coarse one: a little before `since` counts.
fn word_files_since(dir: &Path, since: SystemTime) -> Vec<PathBuf> {
    let since = since.checked_sub(Duration::from_secs(2)).unwrap_or(since);
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            name.ends_with(".docx") && !name.starts_with("~$")
        })
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .filter(|(at, _)| *at >= since)
        .collect();
    files.sort();
    let mut papers: Vec<PathBuf> = Vec::new();
    for (_, path) in files {
        papers.retain(|p| paper_of(p) != paper_of(&path));
        papers.push(path);
    }
    papers
}

fn stopped_error() -> CmdError {
    CmdError::new(
        ErrorCode::PermissionDenied,
        "the person pressed Stop (Dừng): stop this task now, do not try again",
    )
    .vi("Người dùng đã bấm Dừng")
}

/// Where AI apps linked to iAi may write: the person's Downloads.
fn downloads_folder() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .unwrap_or_default()
}

impl App {
    /// "Nhờ AI làm" as its window shows it.
    pub(crate) fn errand_view(&self) -> ErrandView {
        let e = &self.shell.errands;
        ErrandView {
            open: e.open,
            antigravity: e.setup.map(|(_, s)| s).unwrap_or_default(),
            connect_note: e.connect_note.clone(),
            assistants: e.assistants.clone(),
            assistant_note: e.assistant_note.clone(),
            folder: self
                .shell
                .photo_folder
                .as_ref()
                .map(|f| f.display().to_string())
                .unwrap_or_default(),
            photo: {
                let doc = self.docs.active();
                (!self.shell.ui.show_welcome).then(|| doc.tab_title().to_string())
            },
            preset: e.preset,
            forms: self.shell.forms.view(),
            run: e.under.as_ref().map(|u| {
                let stage = match &u.stage {
                    Stage::Waiting if e.launched => "Đang mở Antigravity…".to_string(),
                    Stage::Waiting => "Đang chuyển việc sang Antigravity…".to_string(),
                    Stage::Sent => "Gemini đã nhận việc, đang đọc yêu cầu…".to_string(),
                    Stage::Working => "Gemini đang làm trên iAi".to_string(),
                    Stage::Done => "Xong. Xem lại kết quả trước khi in.".to_string(),
                    Stage::Failed(why) => why.clone(),
                    Stage::Stopped => "Đã dừng.".to_string(),
                };
                let results = &u.results;
                ErrandRunView {
                    title: u.title.clone(),
                    stage,
                    steps: u.steps,
                    last: u.last.clone(),
                    running: u.stage.running(),
                    failed: matches!(u.stage, Stage::Failed(_)),
                    results: results.is_dir().then(|| results.display().to_string()),
                    files: u.files.iter().map(|f| f.display().to_string()).collect(),
                    plan: u.plan.clone(),
                    progress: u
                        .progress
                        .as_ref()
                        .map(|(stage, done, all)| progress_words(stage, *done, *all, u.rounds)),
                    faults: u.faults.clone(),
                    judged: u.redraw && u.sheet.is_some(),
                    verdict: u.verdict,
                }
            }),
        }
    }

    /// The tools Antigravity is told to let run.
    fn agent_tools(&self) -> Vec<String> {
        iai_automation::mcp::tool_names(&self.engine.registry().list())
    }

    /// Read Antigravity's setup again when it is old (the window is open).
    fn read_setup(&mut self, now: bool) {
        let e = &self.shell.errands;
        if !now && e.setup.is_some_and(|(at, _)| at.elapsed() < SETUP_FRESH) {
            return;
        }
        let state = match crate::antigravity::Antigravity::at_home() {
            Some(agy) if agy.installed() => {
                let exe = std::env::current_exe().unwrap_or_default();
                if agy.missing(&exe, &self.agent_tools()).is_empty() {
                    AntigravityState::Ready
                } else {
                    AntigravityState::NotConnected
                }
            }
            _ => AntigravityState::Absent,
        };
        let exe = std::env::current_exe().unwrap_or_default();
        let folder = downloads_folder();
        self.shell.errands.assistants = crate::ui::AiAssistant::ALL
            .into_iter()
            .map(|which| {
                let (installed, connected) = crate::ai_links::state(which, &exe, &folder);
                crate::ui::AssistantView {
                    which,
                    installed,
                    connected,
                }
            })
            .collect();
        self.shell.errands.setup = Some((Instant::now(), state));
    }

    /// Link Claude or ChatGPT to iAi, and let AI into the window so that
    /// it works on what the person sees.
    fn connect_assistant(&mut self, which: crate::ui::AiAssistant) {
        let exe = std::env::current_exe().unwrap_or_default();
        let note = match crate::ai_links::connect(which, &exe, &downloads_folder()) {
            Ok(note) => {
                crate::diag::note("errand", &format!("linked to {}", which.label()));
                self.set_agent_control(true);
                note
            }
            Err(why) => why,
        };
        self.shell.errands.assistant_note = Some(note);
        self.read_setup(true);
    }

    pub(crate) fn errand_intent(&mut self, intent: ErrandIntent) {
        match intent {
            ErrandIntent::Open => {
                self.shell.errands.open = true;
                self.open_quick_side();
                self.shell.forms.load();
                self.read_setup(true);
            }
            ErrandIntent::OpenFor(job) => {
                // The window of both sides: "Người làm" opens with it.
                self.open_quick_side();
                self.shell.forms.load();
                let e = &mut self.shell.errands;
                e.open = true;
                let n = e.preset.map_or(1, |(n, _)| n.wrapping_add(1));
                e.preset = Some((n, job));
                self.read_setup(true);
            }
            ErrandIntent::Close => {
                self.shell.errands.open = false;
                self.shell.quick.open = false;
                self.shell.forms.hide();
            }
            ErrandIntent::Connect => self.connect_antigravity(),
            ErrandIntent::ConnectAssistant(which) => self.connect_assistant(which),
            ErrandIntent::PickFolder => self.pick_photo_folder(),
            ErrandIntent::Send(form) => self.send_errand(&form),
            ErrandIntent::Stop => self.stop_errand(),
            ErrandIntent::Approve => self.errand_verdict(true),
            ErrandIntent::ReviewAgain => self.errand_verdict(false),
            ErrandIntent::OpenResults => {
                if let Some(u) = &self.shell.errands.under {
                    iai_platform::file_manager::open_folder(&u.results);
                }
            }
        }
    }

    fn connect_antigravity(&mut self) {
        let Some(agy) = crate::antigravity::Antigravity::at_home() else {
            return;
        };
        let exe = std::env::current_exe().unwrap_or_default();
        let downloads = downloads_folder();
        let images = crate::antigravity::images_folder();
        let note = match agy.connect(&exe, &self.agent_tools(), &downloads, images.as_deref()) {
            Ok(true) => {
                crate::diag::note("errand", "connected to Antigravity; it starts again");
                if crate::antigravity::startable() {
                    std::thread::spawn(crate::antigravity::restart);
                    "Đã nối. Antigravity đang khởi động lại để nhận cài đặt mới.".to_string()
                } else {
                    "Đã nối. Tắt hẳn Antigravity rồi mở lại một lần để nó nhận cài đặt mới."
                        .to_string()
                }
            }
            Ok(false) => "Đã nối với Antigravity.".to_string(),
            Err(why) => why,
        };
        self.shell.errands.connect_note = Some(note);
        self.read_setup(true);
    }

    /// Hold `form` as an errand for the relay; let agents into the window
    /// (the person asked for one to work here) and into the folder.
    /// The folder of the photo open in the window (its file's, else the one
    /// chosen, else Downloads); `None` when no photo is open.
    fn open_photo_folder(&self) -> Option<PathBuf> {
        let doc = self.docs.active();
        if self.shell.ui.show_welcome {
            return None;
        }
        doc.path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .filter(|d| d.is_dir())
            .or_else(|| self.shell.photo_folder.clone())
            .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")))
    }

    /// The photo open in the window as the AI is sent it: its page flattened
    /// onto white, at most 2048 pixels long, a JPEG in `results`.
    fn photo_to_send(&self, results: &Path) -> Result<Photo, String> {
        let doc = self.docs.active();
        let stem: String = doc
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| doc.tab_title().to_string())
            .chars()
            .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
            .collect();
        let (w, h) = (doc.canvas.width, doc.canvas.height);
        let mut rgba = doc.canvas.flatten_for_export();
        let long = w.max(h).max(1);
        let (sw, sh) = if long > 2048 {
            let scale = 2048.0 / f64::from(long);
            (
                ((f64::from(w) * scale).round() as u32).max(1),
                ((f64::from(h) * scale).round() as u32).max(1),
            )
        } else {
            (w, h)
        };
        if (sw, sh) != (w, h) {
            rgba = crate::core::canvas::downscale_rgba(&rgba, w, h, sw, sh);
        }
        let rgb: Vec<u8> = rgba
            .chunks_exact(4)
            .flat_map(|p| {
                let a = u32::from(p[3]);
                let on_white = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
                [on_white(p[0]), on_white(p[1]), on_white(p[2])]
            })
            .collect();
        let free = |name: &str| {
            let first = results.join(format!("{name}.jpg"));
            (2..100)
                .map(|n| results.join(format!("{name}_{n}.jpg")))
                .fold(
                    first,
                    |found, next| if found.exists() { next } else { found },
                )
        };
        let sent = free(&format!("{stem}_gui_AI"));
        let image = image::RgbImage::from_raw(sw, sh, rgb)
            .ok_or_else(|| "Ảnh đang mở không đọc được".to_string())?;
        image
            .save_with_format(&sent, image::ImageFormat::Jpeg)
            .map_err(|e| format!("Không lưu được ảnh gửi AI: {e}"))?;
        Ok(Photo {
            doc: doc.id.0,
            title: doc.tab_title().to_string(),
            sent,
            keep: free(&format!("{stem}_AI")),
            aspect: aspect(w, h),
        })
    }

    /// The picture open in the window as "Vẽ lại thành vector" names it:
    /// its tab, and the name its SVG and PDF take in `results`.
    fn doc_to_redraw(&self, results: &Path) -> Photo {
        let doc = self.docs.active();
        let stem: String = doc
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| doc.tab_title().to_string())
            .chars()
            .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
            .collect();
        let taken = |base: &Path| {
            base.with_extension("svg").exists() || base.with_extension("pdf").exists()
        };
        let keep = (1..100)
            .map(|n| match n {
                1 => results.join(format!("{stem}_vector")),
                n => results.join(format!("{stem}_vector_{n}")),
            })
            .find(|base| !taken(base))
            .unwrap_or_else(|| results.join(format!("{stem}_vector")));
        Photo {
            doc: doc.id.0,
            title: doc.tab_title().to_string(),
            sent: PathBuf::new(),
            keep,
            aspect: "1:1",
        }
    }

    pub(crate) fn send_errand(&mut self, form: &ErrandForm) {
        if self
            .shell
            .errands
            .under
            .as_ref()
            .is_some_and(|u| u.stage.running())
        {
            return;
        }
        if form.job == ErrandJob::FillForm {
            match self.shell.forms.ask(&form.note) {
                Ok(sent) => {
                    self.set_agent_control(true);
                    if self.agent_control_on() {
                        self.queue_errand(Queued {
                            title: sent.title,
                            prompt: sent.prompt,
                            read: sent.read,
                            write: sent.write,
                            results: sent.results,
                            form: true,
                            redraw: false,
                        });
                    }
                }
                Err(why) => self.shell.status_msg = why,
            }
            return;
        }
        let folder = if form.job.on_open_doc() {
            let Some(folder) = self.open_photo_folder() else {
                self.shell.status_msg = "Mở ảnh cần sửa trước rồi gửi lại".to_string();
                return;
            };
            folder
        } else {
            let Some(folder) = self.shell.photo_folder.clone() else {
                return;
            };
            folder
        };
        if !folder.is_dir() {
            return;
        }
        let results = folder.join(RESULTS);
        if let Err(e) = std::fs::create_dir_all(&results) {
            self.shell.status_msg = format!("Không tạo được thư mục kết quả: {e}");
            return;
        }
        // Online AI's pictures are read where Antigravity puts them.
        let images = online(form)
            .then(crate::antigravity::images_folder)
            .flatten();
        let photo = if form.job == ErrandJob::Vectorize {
            let mut photo = self.doc_to_redraw(&results);
            // The drawing grows on an A4 sheet beside the picture, shown
            // from the start (a sheet already open is drawn on again).
            let on_sheet = self
                .docs
                .active()
                .canvas
                .layer_stack
                .layers
                .iter()
                .any(|l| l.name == "Ảnh gốc (vẽ lại)" && l.is_raster());
            // A part chosen with a selection is all that is redrawn (08/11 the
            // person cut the picture by hand to get that).
            let paper = match form.print.as_str() {
                p @ ("A5" | "A4" | "A3" | "A2") => p,
                _ => "A4",
            };
            let mut args = serde_json::json!({"doc": photo.doc, "paper": paper});
            let sel = &self.docs.active().canvas.selection;
            if sel.active {
                let (x0, y0, x1, y1) = sel.bounding_box_cached();
                if x1 - x0 >= 8.0 && y1 - y0 >= 8.0 {
                    args["rect"] = serde_json::json!({
                        "x": x0.floor() as i32, "y": y0.floor() as i32,
                        "w": (x1 - x0).ceil() as u32, "h": (y1 - y0).ceil() as u32,
                    });
                }
            }
            if !on_sheet
                && let Ok(iai_engine::Reply::Done { result, .. }) =
                    self.execute_command(iai_engine::CommandCall::new("vector.sheet", args))
                && let Some(sheet) = result.get("doc").and_then(Value::as_u64)
            {
                photo.doc = sheet as u32;
            }
            Some(photo)
        } else if form.job.on_open_photo() {
            if images.is_none() {
                self.shell.status_msg = "Máy này chưa có Antigravity để AI vẽ ảnh".to_string();
                return;
            }
            match self.photo_to_send(&results) {
                Ok(p) => Some(p),
                Err(why) => {
                    self.shell.status_msg = why;
                    return;
                }
            }
        } else {
            None
        };
        self.set_agent_control(true);
        if !self.agent_control_on() {
            return;
        }
        let (title, prompt) = ask(form, &folder, images.as_deref(), photo.as_ref());
        let read = images.into_iter().chain([folder]).collect();
        self.queue_errand(Queued {
            title,
            prompt,
            read,
            write: results.clone(),
            results,
            form: false,
            redraw: form.job == ErrandJob::Vectorize,
        });
    }

    /// Hold `to` for the relay, the folders it needs granted.
    fn queue_errand(&mut self, to: Queued) {
        let e = &mut self.shell.errands;
        for dir in to.read {
            if !e.granted.read.contains(&dir) {
                e.granted.read.push(dir);
            }
        }
        if !e.granted.write.contains(&to.write) {
            e.granted.write.push(to.write);
        }
        e.next = e.next.saturating_add(1);
        let id = e.next;
        e.waiting.clear();
        e.waiting.push_back(Errand {
            id,
            title: to.title.clone(),
            prompt: to.prompt,
            model: None,
        });
        e.stopped_until = None;
        e.launched = false;
        let now = Instant::now();
        e.under = Some(Under {
            id,
            title: to.title.clone(),
            results: to.results,
            form: to.form,
            files: Vec::new(),
            sent_at: SystemTime::now(),
            stage: Stage::Waiting,
            steps: 0,
            last: String::new(),
            since: now,
            heard: now,
            plan: Vec::new(),
            progress: None,
            rounds: 0,
            faults: Vec::new(),
            redraw: to.redraw,
            conversation: None,
            sheet: None,
            words: VecDeque::new(),
            nudges: 0,
            nudged: None,
            looked: None,
            verdict: None,
            begun: false,
        });
        crate::diag::note("errand", &format!("{id} sent: {}", to.title));
        // Another iAi window open beside this one may hold the relay.
        if let Some(link) = self.shell.agent_link.as_ref() {
            link.claim();
        }
    }

    fn stop_errand(&mut self) {
        let e = &mut self.shell.errands;
        e.waiting.clear();
        e.stopped_until = Instant::now().checked_add(STOP_HOLD);
        if let Some(u) = e.under.as_mut()
            && u.stage.running()
        {
            u.stage = Stage::Stopped;
            crate::diag::note("errand", &format!("{} stopped by the person", u.id));
        }
    }

    /// Before a command from an agent: refused after "Dừng"; else said on
    /// the status line (it counts once it is made, see `errand_done`).
    pub(crate) fn errand_step(&mut self, op: &Op) -> Option<CmdError> {
        let changes = matches!(op, Op::Execute { .. } | Op::Batch { .. });
        if !changes {
            return None;
        }
        let e = &mut self.shell.errands;
        if e.stopped_until.is_some_and(|t| Instant::now() < t) {
            return Some(stopped_error());
        }
        let label = match op {
            Op::Execute { call } => self
                .engine
                .registry()
                .get(&call.command)
                .map(|c| c.meta().label_vi.to_string())
                .unwrap_or_else(|| call.command.clone()),
            Op::Batch { calls, .. } => format!("{} lệnh một lượt", calls.len()),
            _ => String::new(),
        };
        let e = &mut self.shell.errands;
        if let Some(u) = e.under.as_mut()
            && matches!(u.stage, Stage::Sent | Stage::Working)
        {
            u.stage = Stage::Working;
            u.heard = Instant::now();
            self.shell.status_msg = format!("AI: {label}");
        }
        None
    }

    /// After a command from an agent: a change it made (not a dry run, not
    /// one refused or failed) is a step of the errand under way, and ticks
    /// what it drew off a redraw's plan.
    pub(crate) fn errand_done(&mut self, op: &Op, outcome: &Result<Value, CmdError>) {
        let made = match op {
            Op::Execute { call } => outcome.is_ok() && !call.dry_run,
            Op::Batch { .. } => outcome
                .as_ref()
                .is_ok_and(|v| v.get("failed").is_none_or(Value::is_null)),
            _ => false,
        };
        if !made {
            return;
        }
        let mut label = match op {
            Op::Execute { call } => self
                .engine
                .registry()
                .get(&call.command)
                .map(|c| c.meta().label_vi.to_string())
                .unwrap_or_else(|| call.command.clone()),
            Op::Batch { calls, .. } => format!("{} lệnh một lượt", calls.len()),
            _ => String::new(),
        };
        // A guided redraw: its regions as the checklist, each ticked once
        // drawn over (read off the sheet, not from what the agent says).
        let ticks = match op {
            Op::Execute { call } => call
                .args
                .get("doc")
                .and_then(Value::as_u64)
                .and_then(|d| self.docs.documents.iter().find(|x| u64::from(x.id.0) == d))
                .and_then(|d| crate::pro::cmds::vector_next::region_ticks(&d.canvas)),
            _ => None,
        };
        let e = &mut self.shell.errands;
        if let Some(u) = e.under.as_mut()
            && matches!(u.stage, Stage::Sent | Stage::Working)
        {
            // A vector redraw: its plan shown, its items ticked as drawn.
            if let Op::Execute { call } = op {
                if call.command == "vector.plan" {
                    u.plan = call
                        .args
                        .get("items")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .take(200)
                                .map(|i| (i.to_string(), false))
                                .collect()
                        })
                        .unwrap_or_default();
                } else if let Some(name) = drawn_name(&call.command, &call.args) {
                    tick(&mut u.plan, &name);
                    label = format!("{label}: {name}");
                }
                // A guided redraw: where it stands, and what a review found.
                if call.command == "vector.review" {
                    u.rounds = u.rounds.saturating_add(1);
                    u.faults = call
                        .args
                        .get("faults")
                        .and_then(Value::as_array)
                        .map(|f| {
                            f.iter()
                                .filter_map(|x| x.get("what").and_then(Value::as_str))
                                .take(12)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                }
                if let Ok(v) = outcome
                    && let Some(p) = progress_of(v, u.progress.as_ref())
                {
                    u.progress = Some(p);
                }
                if let Some(ticks) = ticks {
                    u.plan = ticks;
                    u.sheet = call
                        .args
                        .get("doc")
                        .and_then(Value::as_u64)
                        .and_then(|d| u32::try_from(d).ok());
                }
            }
            u.stage = Stage::Working;
            u.steps = u.steps.saturating_add(1);
            u.last = label.clone();
            u.heard = Instant::now();
            self.shell.status_msg = format!("AI: {label}");
        }
    }

    /// Word between the window and an agent or the relay (not a command).
    pub(crate) fn answer_errand_word(&mut self, request: Request) {
        let now = Instant::now();
        let e = &mut self.shell.errands;
        let mine = |u: &Option<Under>, id: u64| u.as_ref().is_some_and(|u| u.id == id);
        let answer: Result<Value, CmdError> = match &request.op {
            Op::NextErrand { .. } => {
                e.relay_seen = Some(now);
                let next = e.waiting.pop_front();
                if let (Some(errand), Some(u)) = (&next, e.under.as_mut())
                    && u.id == errand.id
                {
                    u.heard = now;
                }
                serde_json::to_value(next).map_err(|err| CmdError::internal(err.to_string()))
            }
            Op::ErrandSent {
                errand,
                conversation,
            } => {
                if mine(&e.under, *errand)
                    && let Some(u) = e.under.as_mut().filter(|u| u.stage == Stage::Waiting)
                {
                    u.stage = Stage::Sent;
                    u.heard = now;
                    u.conversation = Some(conversation.clone());
                }
                crate::diag::note(
                    "errand",
                    &format!(
                        "{errand} sent (window {}) in conversation {conversation}",
                        std::process::id()
                    ),
                );
                Ok(Value::Null)
            }
            Op::ErrandFailed { errand, message } => {
                if let Some(u) = e
                    .under
                    .as_mut()
                    .filter(|u| u.id == *errand && u.stage.running())
                {
                    u.stage = Stage::Failed(message.clone());
                }
                crate::diag::note("errand", &format!("{errand} not handed on: {message}"));
                Ok(Value::Null)
            }
            Op::TaskBegin { request: asked } => {
                if let Some(u) = e
                    .under
                    .as_mut()
                    .filter(|u| matches!(u.stage, Stage::Sent | Stage::Working))
                {
                    u.stage = Stage::Working;
                    u.heard = now;
                    u.begun = true;
                }
                let redraw = e
                    .under
                    .as_ref()
                    .is_some_and(|u| u.redraw && u.stage.running());
                crate::diag::note(
                    "errand",
                    &format!(
                        "task begin (window {}){}: {asked}",
                        std::process::id(),
                        if redraw { ", redraw: no skills" } else { "" }
                    ),
                );
                serde_json::to_value(iai_automation::TaskMode {
                    offer_skills: !redraw,
                    learn: !redraw,
                })
                .map_err(|err| CmdError::internal(err.to_string()))
            }
            Op::TaskEnd { status, .. } => {
                // An end before this errand's task began, nothing done for
                // it yet, is an earlier task's: the agent closing a task
                // left open (busy_task) before taking this one (10/11
                // audit: the new errand was marked failed).
                let earlier = e
                    .under
                    .as_ref()
                    .is_some_and(|u| u.stage.running() && !u.begun && u.steps == 0);
                if earlier {
                    crate::diag::note(
                        "errand",
                        &format!("task end {status}: an earlier task's, the errand goes on"),
                    );
                } else if let Some(u) = e
                    .under
                    .as_mut()
                    .filter(|u| matches!(u.stage, Stage::Sent | Stage::Working))
                {
                    u.stage = if status == "done" {
                        Stage::Done
                    } else {
                        Stage::Failed("AI báo không làm xong việc này.".to_string())
                    };
                    u.heard = now;
                    if u.form {
                        u.files = word_files_since(&u.results, u.sent_at);
                    }
                }
                crate::diag::note(
                    "errand",
                    &format!("task end (window {}): {status}", std::process::id()),
                );
                Ok(Value::Null)
            }
            Op::Grants => {
                serde_json::to_value(&e.granted).map_err(|err| CmdError::internal(err.to_string()))
            }
            Op::NextWord { .. } => {
                e.relay_seen = Some(now);
                let word = e.under.as_mut().and_then(|u| {
                    let conversation = u.conversation.clone()?;
                    let text = u.words.pop_front()?;
                    crate::diag::note("errand", &format!("{} word handed on: {text}", u.id));
                    Some(iai_automation::bridge::Word { conversation, text })
                });
                serde_json::to_value(word).map_err(|err| CmdError::internal(err.to_string()))
            }
            _ => Err(CmdError::new(ErrorCode::UnknownCommand, "not word")),
        };
        request.answer(answer);
    }

    /// Every frame: an errand nobody takes starts Antigravity, then is given
    /// up; an agent silent too long is given up; "Dừng" wears off.
    pub(crate) fn poll_errands(&mut self) {
        if self.shell.errands.open {
            self.read_setup(false);
        }
        let now = Instant::now();
        let e = &mut self.shell.errands;
        if e.stopped_until.is_some_and(|t| now >= t) {
            e.stopped_until = None;
        }
        let relay_heard = e
            .relay_seen
            .is_some_and(|t| now.duration_since(t) < RELAY_WAIT);
        let Some(u) = e.under.as_mut() else {
            return;
        };
        match u.stage {
            Stage::Waiting => {
                let waited = now.duration_since(u.since);
                if waited >= TAKE_WAIT {
                    e.waiting.clear();
                    u.stage = Stage::Failed(
                        "Antigravity chưa nhận việc. Mở Antigravity, bấm «Nối với Antigravity» \
                         rồi gửi lại."
                            .to_string(),
                    );
                } else if waited >= RELAY_WAIT && !relay_heard && !e.launched {
                    e.launched = true;
                    crate::antigravity::launch();
                }
            }
            Stage::Sent | Stage::Working if now.duration_since(u.heard) >= QUIET => {
                u.stage = Stage::Failed("Đã lâu không thấy AI làm gì thêm.".to_string());
            }
            // Its turn ended with the work not done (no iai_task_end): it
            // is nudged on, a few times (plan M1.5.5).
            Stage::Sent | Stage::Working
                if u.nudges < NUDGES
                    && u.words.is_empty()
                    && now.duration_since(u.heard) >= NUDGE_AFTER
                    && u.nudged
                        .is_none_or(|t| now.duration_since(t) >= NUDGE_AFTER)
                    && u.looked.is_none_or(|t| now.duration_since(t) >= LOOK_EVERY) =>
            {
                u.looked = Some(now);
                let ended = u
                    .conversation
                    .as_deref()
                    .and_then(crate::antigravity::turn_ended)
                    == Some(true);
                if ended {
                    u.nudges += 1;
                    u.nudged = Some(now);
                    u.heard = now;
                    let text = nudge_words(u);
                    crate::diag::note(
                        "errand",
                        &format!("{} stopped short: nudge {}", u.id, u.nudges),
                    );
                    u.words.push_back(text);
                }
            }
            _ => {}
        }
    }

    /// The person's verdict on a redraw from the window: «Đạt» ends the
    /// review rounds; «Soát thêm» asks the agent for one more round. Kept in
    /// the sheet's notebook (so `vector.next` and `task.ready` follow it)
    /// and told the agent.
    fn errand_verdict(&mut self, good: bool) {
        let Some(u) = self.shell.errands.under.as_mut() else {
            return;
        };
        u.verdict = Some(good);
        let sheet = u.sheet;
        let running = u.stage.running();
        let doc = sheet.map_or_else(String::new, |d| format!(" {{\"doc\": {d}}}"));
        let word = if good {
            format!(
                "Chủ đã xem và duyệt bản vẽ: ĐẠT, không cần soát thêm. Gọi vector.next{doc}: lưu \
                 file nếu nó bảo, rồi iai_task_end."
            )
        } else {
            format!(
                "Chủ yêu cầu SOÁT THÊM MỘT VÒNG. Gọi vector.next{doc} và làm theo: \
                 vector.review_pack, ghi lỗi bằng vector.review, sửa từng lỗi, lưu lại SVG và \
                 PDF, rồi iai_task_end. Kê rõ đã sửa gì."
            )
        };
        crate::diag::note(
            "errand",
            &format!(
                "{} the person: {}",
                u.id,
                if good { "đạt" } else { "soát thêm" }
            ),
        );
        if good {
            if running {
                u.words.push_back(word);
            } else if !matches!(u.stage, Stage::Failed(_)) {
                u.stage = Stage::Done;
            }
        } else {
            u.words.push_back(word);
            // Its work goes on: followed and nudged again.
            if !running {
                u.stage = Stage::Working;
            }
            u.heard = Instant::now();
            u.nudges = 0;
        }
        let Some(doc) = sheet else {
            return;
        };
        if let Some(d) = self.docs.documents.iter_mut().find(|d| d.id.0 == doc)
            && let Some(mut note) = crate::pro::cmds::vector_note::read(&d.canvas)
        {
            if good {
                note.owner_ok = true;
            } else {
                note.owner_ok = false;
                note.owner_more = Some(note.rounds.len() as u32);
            }
            crate::pro::cmds::vector_note::write(&mut d.canvas, &note);
        }
    }
}

/// A path written as on Windows (`C:\a\b`), as this system writes it: the
/// same text on Windows, `/C/a/b` elsewhere. Only text holding `C:\` is
/// changed, so the prompts' other backslashes are left alone.
#[cfg(test)]
pub(crate) fn native(text: &str) -> String {
    if cfg!(windows) || !text.contains(r"C:\") {
        return text.to_string();
    }
    text.replace(r"C:\", "/C/").replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use iai_automation::Host;
    use iai_automation::bridge::{BridgeHost, Control};
    use iai_engine::{CommandCall, Reply};
    use serde_json::json;

    /// 08/11: a dry run (taken back) and a refused call were counted, and
    /// ticked the plan, as if made.
    #[test]
    fn only_a_change_made_ticks_the_plan() {
        let mut app = App::new();
        let dir = std::env::temp_dir();
        app.queue_errand(Queued {
            title: "Vẽ lại".to_string(),
            prompt: String::new(),
            read: Vec::new(),
            write: dir.clone(),
            results: dir,
            form: false,
            redraw: true,
        });
        app.shell.errands.under.as_mut().unwrap().stage = Stage::Sent;
        let plan = Op::Execute {
            call: CommandCall::new("vector.plan", json!({"items": ["Sao"]})),
        };
        app.errand_done(&plan, &Ok(json!({})));
        let draw = |dry_run: bool| {
            let mut call = CommandCall::new("vector.build", json!({"name": "Sao"}));
            call.dry_run = dry_run;
            Op::Execute { call }
        };
        let ticked = |app: &App| app.shell.errands.under.as_ref().unwrap().plan[0].1;
        app.errand_done(&draw(true), &Ok(json!({})));
        assert!(!ticked(&app));
        app.errand_done(&draw(false), &Err(CmdError::internal("no")));
        assert!(!ticked(&app));
        app.errand_done(&draw(false), &Ok(json!({})));
        assert!(ticked(&app));
        assert_eq!(app.shell.errands.under.as_ref().unwrap().steps, 2);
    }

    /// 10/11: a guided redraw's checklist is its sheet's regions, each
    /// ticked once something is drawn over it.
    #[test]
    fn a_guided_redraw_ticks_its_regions_off_the_sheet() {
        let mut app = App::new();
        let dir = std::env::temp_dir();
        let result = |r: Reply| match r {
            Reply::Done { result, .. } => result,
            other => panic!("{other:?}"),
        };
        app.run_with("file.new", json!({"widthPx": 200, "heightPx": 120}))
            .unwrap();
        app.run_with(
            "vector.build",
            json!({"kind": "circle", "cx": 60, "cy": 60, "r": 30, "fill": "#E04040", "name": "Tròn"}),
        )
        .unwrap();
        app.run_with("layer.flatten", json!({})).unwrap();
        let doc = result(app.run_with("vector.sheet", json!({})).unwrap())["doc"]
            .as_u64()
            .unwrap();
        app.run_with("vector.regions", json!({"doc": doc})).unwrap();
        app.queue_errand(Queued {
            title: "Vẽ lại".to_string(),
            prompt: String::new(),
            read: Vec::new(),
            write: dir.clone(),
            results: dir,
            form: false,
            redraw: true,
        });
        app.shell.errands.under.as_mut().unwrap().stage = Stage::Sent;
        let next = Op::Execute {
            call: CommandCall::new("vector.next", json!({"doc": doc})),
        };
        app.errand_done(&next, &Ok(json!({})));
        let plan = || app.shell.errands.under.as_ref().unwrap().plan.clone();
        let before = plan();
        assert!(
            !before.is_empty() && before.iter().all(|(_, d)| !d),
            "{before:?}"
        );
        assert!(before[0].0.starts_with("Vùng 1 · "), "{before:?}");
        // The circle drawn where the picture has it.
        let at = result(app.run_with("vector.objects", json!({"doc": doc})).unwrap());
        let b = &at["objects"][0]["bounds"];
        let (x, y) = (b["x"].as_i64().unwrap(), b["y"].as_i64().unwrap());
        let build = CommandCall::new(
            "vector.build",
            json!({"doc": doc, "kind": "circle", "cx": x + 30, "cy": y + 30, "r": 30,
                   "fill": "#E04040", "name": "Tròn"}),
        );
        app.run_with(&build.command, build.args.clone()).unwrap();
        app.errand_done(&Op::Execute { call: build }, &Ok(json!({})));
        let after = app.shell.errands.under.as_ref().unwrap().plan.clone();
        assert!(after.iter().any(|(_, d)| *d), "{after:?}");
    }

    /// 10/11 (plan M1.5.5): an agent whose turn ended with the redraw not
    /// done is nudged on; «Soát thêm» on the window is kept in the sheet's
    /// notebook and told the agent; «Đạt» ends the rounds.
    #[test]
    fn an_agent_stopped_short_is_nudged_and_the_persons_verdict_told() {
        let brain = std::env::temp_dir().join(format!("iai-brain-{}", std::process::id()));
        let logs = brain.join("conv-1").join(".system_generated").join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("transcript.jsonl"),
            "{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"content\":\"Tôi đã vẽ xong phần nền.\"}\n",
        )
        .unwrap();
        if let Ok(mut b) = crate::antigravity::TEST_BRAIN.lock() {
            *b = Some(brain.clone());
        }
        let mut app = App::new();
        let result = |r: Reply| match r {
            Reply::Done { result, .. } => result,
            other => panic!("{other:?}"),
        };
        app.run_with("file.new", json!({"widthPx": 120, "heightPx": 80}))
            .unwrap();
        app.run_with(
            "vector.build",
            json!({"kind": "circle", "cx": 40, "cy": 40, "r": 20, "fill": "#E04040", "name": "Tròn"}),
        )
        .unwrap();
        app.run_with("layer.flatten", json!({})).unwrap();
        let doc = result(app.run_with("vector.sheet", json!({})).unwrap())["doc"]
            .as_u64()
            .unwrap();
        app.run_with("vector.regions", json!({"doc": doc})).unwrap();
        let dir = std::env::temp_dir();
        app.queue_errand(Queued {
            title: "Vẽ lại".to_string(),
            prompt: String::new(),
            read: Vec::new(),
            write: dir.clone(),
            results: dir,
            form: false,
            redraw: true,
        });
        {
            let u = app.shell.errands.under.as_mut().unwrap();
            u.stage = Stage::Working;
            u.conversation = Some("conv-1".to_string());
        }
        app.errand_done(
            &Op::Execute {
                call: CommandCall::new("vector.next", json!({"doc": doc})),
            },
            &Ok(json!({})),
        );
        // Quiet a while, its turn over: nudged once.
        let long_ago = Instant::now()
            .checked_sub(Duration::from_secs(120))
            .unwrap();
        app.shell.errands.under.as_mut().unwrap().heard = long_ago;
        app.poll_errands();
        let u = app.shell.errands.under.as_ref().unwrap();
        assert_eq!(u.nudges, 1);
        assert!(
            u.words[0].contains("CHƯA XONG") && u.words[0].contains("vector.next"),
            "{:?}",
            u.words
        );
        // Waiting on a tool: no nudge.
        app.shell.errands.under.as_mut().unwrap().words.clear();
        std::fs::write(
            logs.join("transcript.jsonl"),
            "{\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"tool_calls\":[{\"name\":\"x\"}]}\n",
        )
        .unwrap();
        {
            let u = app.shell.errands.under.as_mut().unwrap();
            u.heard = long_ago;
            u.nudged = Some(long_ago);
            u.looked = None;
        }
        app.poll_errands();
        assert!(app.shell.errands.under.as_ref().unwrap().words.is_empty());
        // «Soát thêm»: in the notebook, told the agent.
        app.errand_intent(ErrandIntent::ReviewAgain);
        let note = crate::pro::cmds::vector_note::read(
            &app.docs
                .documents
                .iter()
                .find(|d| u64::from(d.id.0) == doc)
                .unwrap()
                .canvas,
        )
        .unwrap();
        assert_eq!(note.owner_more, Some(0));
        let u = app.shell.errands.under.as_ref().unwrap();
        assert!(
            u.words.iter().any(|w| w.contains("SOÁT THÊM")),
            "{:?}",
            u.words
        );
        assert_eq!(u.verdict, Some(false));
        // «Đạt»: the rounds end.
        app.errand_intent(ErrandIntent::Approve);
        let note = crate::pro::cmds::vector_note::read(
            &app.docs
                .documents
                .iter()
                .find(|d| u64::from(d.id.0) == doc)
                .unwrap()
                .canvas,
        )
        .unwrap();
        assert!(note.owner_ok);
        assert!(crate::pro::cmds::vector_next::reviewed(&note));
        let _ = std::fs::remove_dir_all(&brain);
    }

    #[test]
    fn the_papers_filled_are_each_shown_once_their_last_fill() {
        let dir = std::env::temp_dir().join(format!("iai-errand-papers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sent = SystemTime::now();
        let write = |name: &str| {
            std::fs::write(dir.join(name), b"docx").unwrap();
            std::thread::sleep(Duration::from_millis(30));
        };
        write("Đơn xin việc - AN.docx");
        write("Sơ yếu lý lịch - AN.docx");
        // The CV filled again for a blank it left.
        write("Sơ yếu lý lịch - AN (2).docx");
        write("~$n xin việc - AN.docx");
        write("ghi chú.txt");
        let names: Vec<String> = word_files_since(&dir, sent)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["Đơn xin việc - AN.docx", "Sơ yếu lý lịch - AN (2).docx"]
        );
        assert_eq!(paper_of(Path::new("HĐ (P3).docx")), "HĐ (P3)");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ask_names_the_job_the_folders_and_the_rules() {
        let folder = &PathBuf::from(native(r"C:\Users\A\Downloads\Khach Lan"));
        let form = ErrandForm {
            job: ErrandJob::IdPhotos,
            note: "chị Lan 8 tấm".to_string(),
            backdrop: "blue".to_string(),
            ..ErrandForm::default()
        };
        let images = &PathBuf::from(native(r"C:\Users\A\.gemini\antigravity\brain"));
        let (title, prompt) = ask(&form, folder, Some(images), None);
        assert_eq!(title, "iAi · Ảnh thẻ cho nhiều người · Khach Lan");
        // Online AI is off unless asked for: iAi's own tools only.
        assert!(prompt.contains("Không dùng trợ lý vẽ ảnh"), "{prompt}");
        assert!(!prompt.contains("invoke_subagent"));
        for said in [
            "Làm ảnh thẻ 3x4 nền xanh cho từng người, mỗi người 4 tấm",
            "giấy ảnh 10x15",
            r"Thư mục ảnh của khách: C:\Users\A\Downloads\Khach Lan",
            r"Thư mục kết quả: C:\Users\A\Downloads\Khach Lan\iAi_ket_qua",
            "Người dùng dặn thêm: chị Lan 8 tấm",
            "id_photo.batch",
            "iai_task_begin",
            "Không dùng terminal",
            "iai_task_end",
        ] {
            assert!(prompt.contains(&native(said)), "{said}\n{prompt}");
        }
        let other = ErrandForm {
            job: ErrandJob::Other,
            note: "  Ghép 4 ảnh thành 1 tờ A4  ".to_string(),
            ..ErrandForm::default()
        };
        let (title, prompt) = ask(&other, folder, None, None);
        assert_eq!(title, "iAi · Việc khác · Khach Lan");
        assert!(prompt.contains("Việc: Ghép 4 ảnh thành 1 tờ A4\n"));
        assert!(!prompt.contains("Cách làm gợi ý") && !prompt.contains("dặn thêm"));
        let cards = ask(&ErrandForm::default(), folder, None, None).1;
        assert!(cards.contains("print.card_sheet") && cards.contains("can_cuoc.pdf"));
    }

    #[test]
    fn a_vector_redraw_is_done_with_iais_tools_checked_and_saved() {
        let folder = &PathBuf::from(native(r"C:\Users\A\Downloads\Hoa van"));
        let photo = Photo {
            doc: 3,
            title: "hoa_van.png".to_string(),
            sent: PathBuf::new(),
            keep: folder.join(RESULTS).join("hoa_van_vector"),
            aspect: "1:1",
        };
        let form = ErrandForm {
            job: ErrandJob::Vectorize,
            note: "tô màu đỏ đô".to_string(),
            online: true,
            ..ErrandForm::default()
        };
        // Online AI draws its small illustrations anew, to be placed
        // (plan 08/11, 8.1); nothing else.
        let images = &PathBuf::from(native(r"C:\Users\A\.gemini\antigravity\brain"));
        let (title, prompt) = ask(&form, folder, Some(images), Some(&photo));
        assert_eq!(title, "iAi · Vẽ lại vector · hoa_van.png");
        assert!(
            online(&form)
                && online(&ErrandForm {
                    online: false,
                    ..form.clone()
                })
        );
        assert!(prompt.contains("image-generator"), "{prompt}");
        assert!(!prompt.contains("iai_skill_run"), "{prompt}");
        assert!(
            prompt.contains(&native(r"C:\Users\A\.gemini\antigravity\brain")),
            "{prompt}"
        );
        for said in [
            "iAi tab: doc 3 («hoa_van.png»)",
            "vector.objects {\"doc\": 3}",
            "vector.plan",
            "BACK TO FRONT",
            "vector.outlined",
            "STACK OF SEPARATE CLOSED SHAPES",
            "vector.build",
            "vector.shaping",
            "vector.gradient",
            "vector.glow",
            "vector.shadow",
            "vector.contour",
            "vector.table",
            "vector.extrude",
            "text.fit_to_path",
            "vector.clone",
            "vector.text_arc",
            "vector.look",
            "never follow the jagged pixels",
            "IN VIETNAMESE",
            r#"vector.save {"doc": 3, "path": "C:\Users\A\Downloads\Hoa van\iAi_ket_qua\hoa_van_vector.svg"}"#,
            r"hoa_van_vector.pdf",
            "Người dùng dặn thêm: tô màu đỏ đô",
            "logo phải là của khách",
            "iai_task_end",
            // Every illustration generated and placed; photos kept (09/11).
            r#"vector.art_sample {"doc": 3, "box": its box on the original, "name": "Cô giáo", "folder": "C:\Users\A\Downloads\Hoa van\iAi_ket_qua"}"#,
            "NEVER build an illustration from circles",
            "vector.keep",
            // Lines set by measure, frames dashed as drawn (09/11).
            "vector.text_line {\"doc\": 3, \"box\": its bounds",
            "\"runs\"",
            "\"dash\": [dash, gap]",
            // Frames, rules and grids measured, not guessed (09/11, third try).
            "vector.frames {\"doc\": 3}",
            "ONE failed picture is never a reason to stop",
            // The app leads (09/11, plan M1-M2).
            "vector.regions {\"doc\": 3",
            "vector.next {\"doc\": 3}",
            "vector.review_pack",
            "vector.match_font",
            "-chua-dat",
        ] {
            assert!(prompt.contains(&native(said)), "{said}\n{prompt}");
        }
        assert!(!prompt.contains("layer.via_copy"), "{prompt}");
        assert!(ErrandJob::Vectorize.on_open_doc());
        assert!(!ErrandJob::Vectorize.on_open_photo() && !ErrandJob::Vectorize.online_ok());
    }

    /// A guided redraw's answers move the progress the window shows.
    #[test]
    fn a_guided_redraws_progress_is_read_off_its_answers() {
        let regions = json!({"result": {"count": 75, "kinds": {}}});
        let p = progress_of(&regions, None).unwrap();
        assert_eq!(p, ("draw".to_string(), 0, 75));
        let built = json!({"result": {"layer": 3, "next": {"stage": "draw", "left": 45}}});
        let p = progress_of(&built, Some(&p)).unwrap();
        assert_eq!(p, ("draw".to_string(), 30, 75));
        assert_eq!(
            progress_words(&p.0, p.1, p.2, 0),
            "Đã vẽ 30/75 vùng · đang vẽ"
        );
        let next = json!({"result": {"stage": "review", "regions": 75, "done": 75, "left": 0}});
        let p = progress_of(&next, Some(&p)).unwrap();
        assert_eq!(
            progress_words(&p.0, p.1, p.2, 1),
            "Đã vẽ 75/75 vùng · đang soát vòng 2"
        );
        assert!(progress_of(&json!({"result": {"layer": 1}}), Some(&p)).is_none());
    }

    #[test]
    fn a_redraws_plan_is_ticked_as_its_things_are_drawn() {
        let mut plan: Vec<(String, bool)> = ["Vòng viền", "Bông lúa trái", "Chữ"]
            .iter()
            .map(|s| (s.to_string(), false))
            .collect();
        let draw = |name: &str, group: Option<&str>| {
            let mut args = serde_json::json!({"objects": [1], "name": name});
            if let Some(g) = group {
                args["group"] = Value::String(g.to_string());
            }
            drawn_name("vector.draw", &args)
        };
        tick(&mut plan, &draw("vòng viền", None).unwrap());
        assert!(plan[0].1 && !plan[1].1);
        // A grain in its group ticks the group's item.
        tick(
            &mut plan,
            &draw("Bông lúa trái 1", Some("Bông lúa trái")).unwrap(),
        );
        assert!(plan[1].1);
        let text = drawn_name(
            "vector.text_arc",
            &serde_json::json!({"text": "TRƯỜNG MẦM NON", "name": "Chữ"}),
        );
        tick(&mut plan, &text.unwrap());
        assert!(plan.iter().all(|(_, d)| *d));
        assert_eq!(
            drawn_name("layer.delete", &serde_json::json!({"name": "x"})),
            None
        );
    }

    #[test]
    fn the_open_photo_goes_to_the_ai_and_comes_back_a_layer_of_its_tab() {
        assert_eq!(aspect(3000, 4000), "3:4");
        assert_eq!(aspect(1920, 1080), "16:9");
        assert_eq!(aspect(1000, 1010), "1:1");
        assert_eq!(aspect(4000, 2667), "3:2");
        assert_eq!(aspect(0, 0), "1:1");

        let folder = Path::new(r"C:\khach");
        let images = Path::new(r"C:\Users\A\.gemini\antigravity\brain");
        let photo = Photo {
            doc: 7,
            title: "chi_lan.jpg".to_string(),
            sent: PathBuf::from(r"C:\khach\iAi_ket_qua\chi_lan_gui_AI.jpg"),
            keep: PathBuf::from(r"C:\khach\iAi_ket_qua\chi_lan_AI.jpg"),
            aspect: "3:4",
        };
        let form = ErrandForm {
            job: ErrandJob::EditPhoto,
            note: "thay áo sơ mi trắng".to_string(),
            ..ErrandForm::default()
        };
        let (title, prompt) = ask(&form, folder, Some(images), Some(&photo));
        assert_eq!(title, "iAi · Sửa ảnh · chi_lan.jpg");
        for said in [
            "theo lời dặn: thay áo sơ mi trắng",
            r"Ảnh gửi AI: C:\khach\iAi_ket_qua\chi_lan_gui_AI.jpg",
            "Tab gốc trong iAi: doc 7",
            "invoke_subagent với TypeName \"image-generator\"",
            "khung 3:4",
            "iai_layer_place với {\"doc\": 7, \"from\": {\"path\":",
            "\"fit\": \"cover\"",
            r"C:\khach\iAi_ket_qua\chi_lan_AI.jpg",
            "mặt nạ (mask)",
            "Không được nói \"giữ nguyên 100%\"",
        ] {
            assert!(prompt.contains(said), "{said}\n{prompt}");
        }
        assert!(!prompt.contains("Không dùng trợ lý vẽ ảnh") && !prompt.contains("dặn thêm"));

        // What is sent: the tab flattened, as a JPEG in the results' folder.
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let results = std::env::temp_dir().join(format!("iai-photo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&results);
        std::fs::create_dir_all(&results).unwrap();
        let photo = app.photo_to_send(&results).unwrap();
        let sent = image::open(&photo.sent).unwrap();
        let canvas = &app.docs.active().canvas;
        assert!(sent.width() <= 2048 && sent.height() <= 2048);
        assert_eq!(photo.aspect, aspect(canvas.width, canvas.height));
        assert_eq!(photo.doc, app.docs.active().id.0);
        assert!(photo.keep.starts_with(&results) && !photo.keep.exists());
        // A second send keeps the first copy.
        let again = app.photo_to_send(&results).unwrap();
        assert_ne!(again.sent, photo.sent);
        let _ = std::fs::remove_dir_all(&results);
    }

    #[test]
    fn thay_ao_ai_draws_the_photo_once_and_brings_it_back_as_one_layer() {
        let folder = Path::new(r"C:\khach");
        let images = Path::new(r"C:\Users\A\.gemini\antigravity\brain");
        let photo = Photo {
            doc: 4,
            title: "chi_lan.jpg".to_string(),
            sent: PathBuf::from(r"C:\khach\iAi_ket_qua\chi_lan_gui_AI.jpg"),
            keep: PathBuf::from(r"C:\khach\iAi_ket_qua\chi_lan_AI.jpg"),
            aspect: "3:4",
        };
        // No clothes picked: a white shirt.
        let form = ErrandForm {
            job: ErrandJob::DressIdPhoto,
            ..ErrandForm::default()
        };
        let (title, prompt) = ask(&form, folder, Some(images), Some(&photo));
        assert_eq!(title, "iAi · Thay áo AI · chi_lan.jpg");
        for said in [
            "mặc áo sơ mi trắng",
            "Tab gốc trong iAi: doc 4",
            "invoke_subagent với TypeName \"image-generator\"",
            "Khung 3:4",
            "iai_layer_place với {\"doc\": 4,",
            "\"name\": \"AI: Thay áo\"",
            "Không kiểm lại, không nhờ vẽ lại",
            "Không được nói \"giữ nguyên 100%\"",
        ] {
            assert!(prompt.contains(said), "{said}\n{prompt}");
        }
        // Nothing of the old fitting: no grey gap, no face laid on face.
        for unsaid in ["vùng XÁM", "id_photo.dress", "keepClothes", "file.export"] {
            assert!(!prompt.contains(unsaid), "{unsaid}\n{prompt}");
        }
        // Other clothes, and the person's words.
        let form = ErrandForm {
            job: ErrandJob::DressIdPhoto,
            shirt: "vest".to_string(),
            note: "cà vạt xanh".to_string(),
            ..ErrandForm::default()
        };
        let (_, prompt) = ask(&form, folder, Some(images), Some(&photo));
        for said in [
            "mặc áo vest đen, bên trong sơ mi trắng",
            "Người dùng dặn thêm: cà vạt xanh",
        ] {
            assert!(prompt.contains(said), "{said}\n{prompt}");
        }
    }

    #[test]
    fn online_ai_draws_only_hard_cases_it_was_allowed_and_never_id_cards() {
        let folder = Path::new(r"C:\khach");
        let images = Path::new(r"C:\Users\A\.gemini\antigravity\brain");
        let dressed = ErrandForm {
            job: ErrandJob::IdPhotos,
            online: true,
            shirt: "white_shirt".to_string(),
            ..ErrandForm::default()
        };
        let prompt = ask(&dressed, folder, Some(images), None).1;
        for said in [
            "Mọi người mặc áo sơ mi trắng",
            "invoke_subagent với TypeName \"image-generator\"",
            r"Ảnh vẽ xong nằm trong thư mục C:\Users\A\.gemini\antigravity\brain",
            "ẢNH ĐÃ THAY ÁO",
            "không được nói \"giữ nguyên 100%\"",
        ] {
            assert!(prompt.contains(said), "{said}\n{prompt}");
        }
        assert!(!prompt.contains("Không dùng trợ lý vẽ ảnh"));
        // Online, clothes kept: hard cases only, the usual steps.
        let kept = ErrandForm {
            shirt: String::new(),
            ..dressed.clone()
        };
        let prompt = ask(&kept, folder, Some(images), None).1;
        assert!(prompt.contains("image-generator") && !prompt.contains("ẢNH ĐÃ THAY ÁO"));
        // ID cards are never drawn anew, whatever the switch says.
        let cards = ErrandForm {
            job: ErrandJob::IdCards,
            online: true,
            ..ErrandForm::default()
        };
        let prompt = ask(&cards, folder, Some(images), None).1;
        assert!(prompt.contains("Không dùng trợ lý vẽ ảnh") && !prompt.contains("invoke_subagent"));
        // No folder for the pictures (no Antigravity): offline, through and through.
        let prompt = ask(&dressed, folder, None, None).1;
        assert!(prompt.contains("Không dùng trợ lý vẽ ảnh") && !prompt.contains("sơ mi"));
    }

    /// The window's frames, as `poll_agent_link` answers what comes in.
    fn frames_until(app: &mut App, done: &std::thread::JoinHandle<impl Send>) {
        let start = Instant::now();
        while !done.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(60));
            app.poll_agent_link();
            app.poll_errands();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A form: the cards' folders to read, the template's to write in;
    /// done, the Word file it made is offered.
    #[test]
    fn a_form_goes_with_its_cards_and_its_word_file_is_offered_when_done() {
        use crate::app::forms_errand::{FILLED, FormsPick};
        let dir = std::env::temp_dir().join(format!("iai-errand-form-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let zalo = dir.join("zalo");
        std::fs::create_dir_all(&zalo).unwrap();
        let template = dir.join("đơn xin việc.docx");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("crates/iai-pro/testdata/mau/don_xin_viec.docx");
        std::fs::copy(&source, &template).unwrap();
        let mut app = App::new();
        app.shell.forms.keep_maps_in(dir.join("maps"));
        app.forms_picked(FormsPick::Folder, vec![dir.clone()]);
        app.forms_step(&CommandCall::new(
            crate::ui::dialogs::FORMS_WINDOW,
            json!({"op": "template", "path": template.display().to_string()}),
        ));
        let card = zalo.join("truoc.jpg");
        app.forms_picked(FormsPick::Cards("chinh".to_string()), vec![card.clone()]);
        let file =
            std::env::temp_dir().join(format!("iai-errand-form-{}.json", std::process::id()));
        app.shell.agent_link = Some(app.start_agent_link(file.clone()).unwrap());
        let control = Control::read(&file).unwrap();

        app.send_errand(&ErrandForm {
            job: ErrandJob::FillForm,
            note: "xin làm thợ may".to_string(),
            ..ErrandForm::default()
        });
        let e = &app.shell.errands;
        let asked = &e.waiting[0];
        assert_eq!(asked.title, "iAi · Điền giấy · đơn xin việc");
        assert!(asked.prompt.contains(&card.display().to_string()));
        assert!(
            asked.prompt.contains("forms.read_card") && asked.prompt.contains("xin làm thợ may")
        );
        assert_eq!(e.granted.read, [zalo.clone()]);
        assert_eq!(e.granted.write, [dir.clone()]);
        let results = dir.join(FILLED);
        assert_eq!(e.under.as_ref().unwrap().results, results);

        // An earlier task the agent closes before taking this one (busy_task)
        // is not this errand's end (10/11 audit).
        if let Some(u) = app.shell.errands.under.as_mut() {
            u.stage = Stage::Sent;
        }
        let control_again = control.clone();
        let earlier = std::thread::spawn(move || {
            BridgeHost::connect(&control_again)
                .unwrap()
                .task_end("failed", "");
        });
        frames_until(&mut app, &earlier);
        earlier.join().unwrap();
        assert_eq!(app.shell.errands.under.as_ref().unwrap().stage, Stage::Sent);

        // The agent fills it and says so: its file is there to open.
        if let Some(u) = app.shell.errands.under.as_mut() {
            u.stage = Stage::Working;
            u.begun = true;
        }
        let filled = results.join("Đơn xin việc - NGUYỄN VĂN A.docx");
        std::fs::write(&filled, b"docx").unwrap();
        let agent = std::thread::spawn(move || {
            BridgeHost::connect(&control).unwrap().task_end("done", "");
        });
        frames_until(&mut app, &agent);
        agent.join().unwrap();
        let run = app.errand_view().run.unwrap();
        assert_eq!(run.stage, "Xong. Xem lại kết quả trước khi in.");
        assert_eq!(run.files, vec![filled.display().to_string()]);
        app.set_agent_control(false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_errand_goes_to_the_relay_and_the_agents_work_is_followed_until_stopped() {
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        let folder = std::env::temp_dir().join(format!("iai-errand-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        app.shell.photo_folder = Some(folder.clone());
        let file = std::env::temp_dir().join(format!("iai-errand-{}.json", std::process::id()));
        app.shell.agent_link = Some(app.start_agent_link(file.clone()).unwrap());
        let control = Control::read(&file).unwrap();

        app.send_errand(&ErrandForm {
            job: ErrandJob::ScanCleanup,
            ..ErrandForm::default()
        });
        assert!(app.errand_view().run.unwrap().running);
        assert_eq!(
            app.errand_view().run.unwrap().stage,
            "Đang chuyển việc sang Antigravity…"
        );
        // No second errand while one is under way.
        app.send_errand(&ErrandForm::default());
        assert_eq!(app.shell.errands.waiting.len(), 1);
        assert!(app.shell.errands.waiting[0].title.contains("Làm sạch"));

        // The relay takes it and hands it on.
        let relay = std::thread::spawn({
            let control = control.clone();
            move || {
                let mut relay = BridgeHost::connect(&control).unwrap();
                let errand = relay.next_errand("antigravity").unwrap().unwrap();
                let again = relay.next_errand("antigravity").unwrap();
                relay.errand_sent(errand.id, "c0ffee").unwrap();
                (errand, again)
            }
        });
        frames_until(&mut app, &relay);
        let (errand, again) = relay.join().unwrap();
        assert!(errand.title.contains("Làm sạch ảnh chụp giấy tờ") && again.is_none());
        assert!(errand.prompt.contains("image.scan_cleanup"));
        assert_eq!(
            app.errand_view().run.unwrap().stage,
            "Gemini đã nhận việc, đang đọc yêu cầu…"
        );
        // Word for its conversation goes to the relay, once.
        app.shell
            .errands
            .under
            .as_mut()
            .unwrap()
            .words
            .push_back("Làm tiếp".to_string());
        let word = std::thread::spawn({
            let control = control.clone();
            move || {
                let mut relay = BridgeHost::connect(&control).unwrap();
                let first = relay.next_word("antigravity").unwrap();
                let again = relay.next_word("antigravity").unwrap();
                (first, again)
            }
        });
        frames_until(&mut app, &word);
        let (first, again) = word.join().unwrap();
        assert_eq!(
            first,
            Some(iai_automation::bridge::Word {
                conversation: "c0ffee".to_string(),
                text: "Làm tiếp".to_string()
            })
        );
        assert!(again.is_none());

        // The agent works on the window: each command is a step.
        let agent = std::thread::spawn({
            let control = control.clone();
            move || {
                let mut agent = BridgeHost::connect(&control).unwrap();
                agent.task_begin("Làm sạch ảnh chụp giấy tờ");
                let grants = agent.grants();
                agent
                    .execute(CommandCall::new(
                        "file.new",
                        json!({"widthPx": 20, "heightPx": 10}),
                    ))
                    .unwrap();
                grants
            }
        });
        frames_until(&mut app, &agent);
        let grants = agent.join().unwrap();
        assert_eq!(grants.read, [folder.clone()]);
        assert_eq!(grants.write, [folder.join(RESULTS)]);
        let run = app.errand_view().run.unwrap();
        assert_eq!(
            (run.steps, run.stage.as_str()),
            (1, "Gemini đang làm trên iAi")
        );
        assert!(run.running && run.results.is_some());

        // "Dừng": the agent's next calls are refused.
        app.stop_errand();
        let stopped = std::thread::spawn(move || {
            let mut agent = BridgeHost::connect(&control).unwrap();
            let change = agent.execute(CommandCall::new(
                "file.new",
                json!({"widthPx": 4, "heightPx": 4}),
            ));
            let look = agent.execute(CommandCall::new("doc.list", json!({})));
            agent.task_end("cancelled", "");
            (change, look)
        });
        frames_until(&mut app, &stopped);
        let (change, look) = stopped.join().unwrap();
        assert_eq!(change.unwrap_err().code, ErrorCode::PermissionDenied);
        assert_eq!(look.unwrap_err().code, ErrorCode::PermissionDenied);
        let run = app.errand_view().run.unwrap();
        assert_eq!(run.stage, "Đã dừng.");
        assert!(!run.running);
        app.set_agent_control(false);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

/// Opt-in, against the real Antigravity: IAI_ERRAND_PROBE is a folder of
/// photos. A window with no screen lets AI in through the real control
/// file, sends an errand on that folder ("Làm sạch ảnh chụp giấy tờ"
/// unless told otherwise) and follows it for up to ten minutes; what it
/// heard is printed.
#[cfg(test)]
mod probe {
    use super::*;

    #[test]
    #[ignore]
    fn probe_errand_end_to_end() {
        let Ok(folder) = std::env::var("IAI_ERRAND_PROBE") else {
            return;
        };
        // A window the person has open lets AI in: its file is not to be
        // taken, nor its agents' calls drawn into a trial.
        if crate::agent::control_file().exists() {
            println!("another iAi window lets AI in: not run");
            return;
        }
        let mut app = App::new();
        app.shell.ui.show_welcome = false;
        app.shell.photo_folder = Some(PathBuf::from(&folder));
        app.set_agent_control(true);
        assert!(app.agent_control_on(), "{:?}", app.shell.agent_link_error);
        // IAI_ERRAND_FORM: a JSON file of the window's fields, {"job": "ids" |
        // "photo" | "dress" | "other" | "scan" (the default), "note", "online",
        // "shirt"}.
        let given: serde_json::Value = std::env::var("IAI_ERRAND_FORM")
            .ok()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let text = |k: &str| given[k].as_str().unwrap_or_default().to_string();
        let form = ErrandForm {
            job: match text("job").as_str() {
                "ids" => ErrandJob::IdPhotos,
                "photo" => ErrandJob::EditPhoto,
                "dress" => ErrandJob::DressIdPhoto,
                "other" => ErrandJob::Other,
                _ => ErrandJob::ScanCleanup,
            },
            note: text("note"),
            online: given["online"].as_bool().unwrap_or(false),
            shirt: text("shirt"),
            ..ErrandForm::default()
        };
        println!("form: {form:?}");
        let go = |app: &mut App, command: &str, args: serde_json::Value| {
            let reply = app
                .execute_command(iai_engine::CommandCall::new(command, args))
                .unwrap();
            let waited = Instant::now();
            while let iai_engine::Reply::Started { job } = &reply {
                app.poll_engine();
                if !matches!(
                    app.engine.job_state(*job),
                    Some(iai_engine::JobState::Running { .. })
                ) || waited.elapsed() > Duration::from_secs(120)
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        // "open": a photo opened in the window first, for the jobs on it; an
        // ID photo made of it to dress.
        let open = text("open");
        if !open.is_empty() {
            go(&mut app, "file.open", serde_json::json!({"path": open}));
            if form.job == ErrandJob::DressIdPhoto {
                go(
                    &mut app,
                    "id_photo.make",
                    serde_json::json!({"size": "3x4", "backdrop": "white"}),
                );
            }
            let doc = app.docs.active();
            println!(
                "opened: {} {}x{}, {} layer(s)",
                doc.tab_title(),
                doc.canvas.width,
                doc.canvas.height,
                doc.canvas.layer_count()
            );
        }
        app.send_errand(&form);
        println!("granted: {:?}", app.shell.errands.granted);
        let start = Instant::now();
        let mut said = String::new();
        loop {
            app.poll_agent_link();
            app.poll_errands();
            let run = app.errand_view().run.unwrap();
            let now = format!("{} · {} bước · {}", run.stage, run.steps, run.last);
            if now != said {
                println!("{:>6.1}s  {now}", start.elapsed().as_secs_f32());
                said = now;
            }
            if !run.running || start.elapsed() > Duration::from_secs(600) {
                println!("docs open: {}", app.docs.documents.len());
                let ids: Vec<u32> = app.docs.documents.iter().map(|d| d.id.0).collect();
                for id in ids {
                    let seen = app.execute_command(iai_engine::CommandCall::new(
                        "doc.inspect",
                        serde_json::json!({"doc": id}),
                    ));
                    if let Ok(reply) = seen {
                        let r = reply.result().cloned().unwrap_or_default();
                        let names: Vec<&str> = r["layers"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|l| l["name"].as_str()).collect())
                            .unwrap_or_default();
                        println!("doc {id} «{}»: layers {names:?}", r["title"]);
                    }
                    // How each tab looks, in the trial's results' folder.
                    let shot = Path::new(&folder)
                        .join(RESULTS)
                        .join(format!("_probe_doc{id}.jpg"));
                    let _ = app.execute_command(iai_engine::CommandCall::new(
                        "file.export",
                        serde_json::json!({"doc": id, "path": shot.display().to_string()}),
                    ));
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        app.set_agent_control(false);
    }
}
