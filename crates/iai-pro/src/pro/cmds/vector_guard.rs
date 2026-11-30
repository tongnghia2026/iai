//! What an agent may not do on a redraw sheet (plan 08/11, §1.6): the
//! engine asks [`before`] before each of an agent's calls, the person's
//! never. Each refusal names its gate in `hint.gate` (the journal writes
//! it) and the call to make instead.

use iai_engine::{CmdError, CommandCall, ErrorCode, Session};
use serde_json::{Value, json};

use super::vector_beside;
use crate::core::trace::letters;
use crate::core::trace::objects::Objects;

/// A refusal by gate `gate`, with what to do instead.
pub fn refuse(gate: &str, en: &str, vi: &str, instead: Value) -> CmdError {
    let mut hint = json!({"gate": gate});
    if let (Some(h), Some(more)) = (hint.as_object_mut(), instead.as_object()) {
        for (k, v) in more {
            h.insert(k.clone(), v.clone());
        }
    }
    CmdError::new(ErrorCode::NotEnabled, format!("{gate}: {en}"))
        .vi(vi)
        .with_hint(hint)
}

/// The document a call works on, when it names one or one is shown.
fn target(s: &Session<'_>, call: &CommandCall) -> Option<u32> {
    let named = call
        .args
        .get("doc")
        .and_then(Value::as_u64)
        .and_then(|d| u32::try_from(d).ok());
    s.doc_id(named).ok()
}

/// Whether the call works on a redraw sheet (or a page laid out beside its
/// picture).
pub fn on_sheet(s: &Session<'_>, call: &CommandCall) -> bool {
    target(s, call)
        .and_then(|d| s.canvas(Some(d)).ok())
        .is_some_and(vector_beside::is_beside)
}

/// G2 / G3: an agent's drawing or tracing of `ids` on a redraw sheet,
/// refused when half its ink or more is letters (08/11 the price list's
/// words came out as blobs). `force` does not pass it. The refusal gives
/// each line's box for vector.text_line.
pub fn letters_refused(s: &Session<'_>, doc: u32, objs: &Objects, ids: &[u32]) -> Option<CmdError> {
    if s.source() != iai_engine::Source::Agent
        || !s.canvas(Some(doc)).is_ok_and(vector_beside::is_beside)
    {
        return None;
    }
    let mut lines = letters::lines(objs);
    // Shapes alone can take a row of stars or a drawn dress's folds for
    // letters (the second try, 09/11, eight times): when the OCR model is
    // here, a line counts only when it reads as words.
    lines.retain(|l| !l.ids.iter().any(|i| ids.contains(i)) || reads_as_words(objs, l));
    let text = letters::letter_ids(&lines);
    if letters::letter_share(objs, ids, &text) < 0.5 {
        return None;
    }
    let calls: Vec<Value> = lines
        .iter()
        .filter(|l| l.ids.iter().any(|i| ids.contains(i)))
        .take(6)
        .map(|l| {
            json!({"command": "vector.text_line", "args": {
                "doc": doc,
                "box": {"x": l.bounds.0, "y": l.bounds.1,
                    "w": l.bounds.2 - l.bounds.0, "h": l.bounds.3 - l.bounds.1},
                "text": "<the words on the picture there, with every Vietnamese mark>"
            }})
        })
        .collect();
    Some(refuse(
        "is_text",
        "these are letters: set them as real text with vector.text_line (the lines' boxes are \
         in hint.calls; read the words on the picture yourself), never as traced or drawn \
         shapes",
        "Đây là chữ: gõ bằng vector.text_line, không dò nét",
        json!({"calls": calls}),
    ))
}

/// The OCR model, loaded once for the gate.
static READER: std::sync::Mutex<Option<iai_ai::ai::ocr::LineReader>> = std::sync::Mutex::new(None);

/// Whether line `l` reads as words, by the OCR model; `true` when the model
/// is not on this machine or cannot read (the shapes' judgement stands).
fn reads_as_words(objs: &Objects, l: &letters::Line) -> bool {
    if !iai_ai::ai::ocr::any_model() {
        return true;
    }
    let Ok(mut reader) = READER.lock() else {
        return true;
    };
    if reader.is_none() {
        // The Vietnamese reader when the person put it there.
        *reader = iai_ai::ai::ocr::load_best().ok();
    }
    let Some(r) = reader.as_mut() else {
        return true;
    };
    let (rgb, w, h) = letters::strip(objs, l);
    match r.read(&rgb, w, h) {
        Ok((read, sure)) => letters::reads_as_words(objs, l, &read, sure),
        Err(_) => true,
    }
}

/// The lines of letters of `objs` that are words: those the shapes alone
/// leave in doubt (two to four letters, or far taller than the page's
/// print) are read by the OCR model when it is here, and dropped when they
/// do not read as words.
pub fn word_lines(objs: &Objects) -> Vec<letters::Line> {
    let mut lines = letters::lines(objs);
    let mut talls: Vec<f32> = lines
        .iter()
        .filter(|l| l.ids.len() >= 5)
        .map(|l| l.tall)
        .collect();
    talls.sort_by(f32::total_cmp);
    let print = talls.get(talls.len() / 2).copied().unwrap_or(f32::MAX);
    // Print smaller than 12 px is past the model's reading, and too small
    // to be a drawing's part that matters.
    lines.retain(|l| {
        (l.ids.len() >= 5 && l.tall <= 2.0 * print) || l.tall < 12.0 || reads_as_words(objs, l)
    });
    lines
}

/// The calls that put a drawing's part on a sheet (gate G11).
fn builds(command: &str) -> bool {
    matches!(
        command,
        "vector.draw"
            | "vector.build"
            | "vector.trace"
            | "vector.outlined"
            | "vector.text_line"
            | "vector.place_art"
            | "vector.keep"
            | "vector.lettering"
            | "vector.clone"
            | "vector.repeat"
            | "vector.freeform"
            | "vector.text_arc"
            | "text.add"
            | "text.set"
    )
}

/// The engine's guard for an agent's calls.
pub fn before(s: &mut Session<'_>, call: &CommandCall) -> Result<(), CmdError> {
    // G1: a dry run was taken back after it ran, and looked to the agent as
    // a first call that did nothing (27 of them on 08/11).
    // The same put inside the command's args (09/11): the command took it
    // for an unknown field and the turn was lost. Said plainly, with the
    // call to make.
    if let Some(args) = call.args.as_object()
        && args.contains_key("dryRun")
    {
        let mut clean = args.clone();
        clean.remove("dryRun");
        return Err(refuse(
            "dry_run_off",
            "dryRun is no argument of a command (and no dry run on a redraw sheet): call again \
             with the args in hint.retry, and edit.undo if it comes out wrong",
            "Bỏ dryRun ra khỏi args rồi gọi lại",
            json!({"retry": {"command": call.command, "args": Value::Object(clean)}}),
        ));
    }
    if call.dry_run && on_sheet(s, call) {
        return Err(refuse(
            "dry_run_off",
            "no dry run on a redraw sheet: call again without dryRun, and edit.undo if it \
             came out wrong",
            "Trên tờ vẽ lại không chạy thử: gọi thật, sai thì hoàn tác",
            json!({"retry": {"command": call.command, "args": call.args}}),
        ));
    }
    // G8: a review round is open: the drawing waits for its verdict, so
    // the reviewer only looks (plan §1.7, way C).
    if super::vector_next::draws(&call.command)
        && let Some(d) = target(s, call)
        && let Some(round) = s
            .canvas(Some(d))
            .ok()
            .and_then(super::vector_note::read)
            .and_then(|n| n.reviewing)
    {
        return Err(refuse(
            "reviewing",
            &format!(
                "review round {round} is open: look and give its faults with vector.review \
                 first; the drawing waits"
            ),
            "Đang soát: ghi lỗi bằng vector.review trước, rồi mới sửa",
            json!({"call": {"command": "vector.review", "args": {"doc": d, "round": round,
                "faults": [], "verdict": "<ok|fix>"}}}),
        ));
    }
    // G11: an agent the app leads (it asked vector.next) draws once the
    // picture is cut into regions, so every part is counted and checked
    // (plan §1.6). A customer's PDF / SVG goes in by vector.import first.
    if builds(&call.command)
        && s.source() == iai_engine::Source::Agent
        && let Some(d) = target(s, call)
        && let Some(note) = s
            .canvas(Some(d))
            .ok()
            .filter(|c| vector_beside::is_beside(c))
            .and_then(super::vector_note::read)
        && note.led
        && note.regions.is_empty()
    {
        return Err(refuse(
            "regions_first",
            "cut the picture into regions first: vector.regions (hint.call), then draw what              vector.next says, region by region",
            "Chia vùng trước (vector.regions), rồi mới vẽ theo vector.next",
            json!({"call": {"command": "vector.regions", "args": {"doc": d}}}),
        ));
    }
    // G4: the drawing moves beside the picture by itself; an agent that
    // moved it again sent layers off the sheet (08/11).
    if matches!(
        call.command.as_str(),
        "layer.free_transform" | "layer.transform"
    ) && let Some(d) = target(s, call)
        && let Some(at) = s.canvas(Some(d)).ok().and_then(vector_beside::layout)
    {
        let num = |k: &str| call.args.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let (dx, dy) = (num("dx"), num("dy"));
        let reach = f64::from(at.dx);
        if dy.abs() <= reach * 0.05 && (dx.abs() - reach).abs() <= (reach * 0.02).max(4.0) {
            return Err(refuse(
                "sheet_moves_itself",
                "the app moves what is drawn over the picture to the drawing's side by itself: \
                 draw at the picture's places and leave the moving to it",
                "App tự dời bản vẽ sang bên phải; đừng dời tay",
                json!({}),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iai_engine::{Engine, HeadlessWorkspace, Policy, Source};

    /// A picture opened and its redraw sheet made, by the person.
    fn sheet(engine: &mut Engine, ws: &mut HeadlessWorkspace) -> u32 {
        let mut s = engine.session(ws);
        s.execute(CommandCall::new(
            "file.new",
            json!({"widthPx": 40, "heightPx": 30}),
        ))
        .unwrap();
        let r = s
            .execute(CommandCall::new("vector.sheet", json!({})))
            .unwrap();
        r.result().unwrap()["doc"].as_u64().unwrap() as u32
    }

    #[test]
    fn an_agents_dry_run_on_a_sheet_is_refused_elsewhere_not() {
        let mut engine = Engine::new(super::super::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let doc = sheet(&mut engine, &mut ws);
        let mut s = engine.session(&mut ws);
        let mut call = CommandCall::new("layer.new", json!({"doc": doc}));
        call.dry_run = true;
        let e = s.execute(call.clone()).unwrap_err();
        assert_eq!(e.hint.as_ref().unwrap()["gate"], "dry_run_off", "{e:?}");
        call.dry_run = false;
        assert!(s.execute(call).is_ok());
        // Put inside the args (09/11): refused anywhere, with the call to
        // make without it.
        let e = s
            .execute(CommandCall::new(
                "layer.new",
                json!({"doc": 1, "dryRun": true}),
            ))
            .unwrap_err();
        assert_eq!(e.hint.as_ref().unwrap()["gate"], "dry_run_off", "{e:?}");
        assert_eq!(
            e.hint.as_ref().unwrap()["retry"]["args"],
            json!({"doc": 1}),
            "{e:?}"
        );
        // On the picture's own tab a dry run still runs.
        let mut call = CommandCall::new("layer.new", json!({"doc": 1}));
        call.dry_run = true;
        assert!(s.execute(call).is_ok());
    }

    #[test]
    fn the_persons_calls_are_never_asked() {
        let mut engine = Engine::new(super::super::registry(), Source::Gui, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        let doc = sheet(&mut engine, &mut ws);
        let mut call = CommandCall::new("layer.new", json!({"doc": doc}));
        call.dry_run = true;
        assert!(engine.session(&mut ws).execute(call).is_ok());
    }

    use iai_engine::{Reply, Workspace};

    fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
        match e.session(ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        }
    }

    /// A picture with the words «GIA 50K» and a star beside them, made
    /// flat, and its sheet: the sheet's doc.
    fn words_and_star(e: &mut Engine, ws: &mut HeadlessWorkspace) -> u32 {
        run(e, ws, "file.new", json!({"widthPx": 320, "heightPx": 120}));
        run(
            e,
            ws,
            "text.add",
            json!({"text": "GIA 50K", "x": 10, "y": 30, "sizePx": 48, "font": "Arial",
                "bold": true, "color": "#202020"}),
        );
        run(
            e,
            ws,
            "vector.build",
            json!({"kind": "star", "cx": 270, "cy": 60, "r": 40, "inner": 18, "sides": 5,
                "fill": "#E0A020", "name": "Sao"}),
        );
        run(e, ws, "layer.flatten", json!({}));
        let r = run(e, ws, "vector.sheet", json!({}));
        r["doc"].as_u64().unwrap() as u32
    }

    /// The objects of the picture on `doc`: (id, colour, x0) each.
    fn objects(e: &mut Engine, ws: &mut HeadlessWorkspace, doc: u32) -> Vec<(u32, String, i64)> {
        let r = run(e, ws, "vector.objects", json!({"doc": doc}));
        r["objects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| {
                (
                    o["id"].as_u64().unwrap() as u32,
                    o["color"].as_str().unwrap().to_string(),
                    o["bounds"]["x"].as_i64().unwrap(),
                )
            })
            .collect()
    }

    /// G11: once the app leads (the agent asked vector.next), a drawing's
    /// part waits until the picture is cut into regions; a sheet nobody
    /// asked the lead of is as before.
    #[test]
    fn an_agent_the_app_leads_cuts_regions_before_drawing() {
        let mut e = Engine::new(super::super::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let doc = words_and_star(&mut e, &mut ws);
        let star = json!({"doc": doc, "kind": "circle", "cx": 10, "cy": 10, "r": 5,
            "fill": "#E0A020", "name": "Thử"});
        // Not led yet: drawn as before.
        run(&mut e, &mut ws, "vector.build", star.clone());
        run(&mut e, &mut ws, "edit.undo", json!({"doc": doc}));
        run(&mut e, &mut ws, "vector.next", json!({"doc": doc}));
        let err = e
            .session(&mut ws)
            .execute(CommandCall::new("vector.build", star.clone()))
            .unwrap_err();
        let hint = err.hint.as_ref().unwrap();
        assert_eq!(hint["gate"], "regions_first", "{err:?}");
        assert_eq!(hint["call"]["command"], "vector.regions", "{err:?}");
        // Reading still goes.
        run(&mut e, &mut ws, "vector.objects", json!({"doc": doc}));
        run(&mut e, &mut ws, "vector.regions", json!({"doc": doc}));
        run(&mut e, &mut ws, "vector.build", star);
    }

    /// 08/11: the price list's words were drawn as blobs (plan M0.3).
    #[test]
    fn letters_on_a_sheet_are_text_never_shapes() {
        let mut e = Engine::new(super::super::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let doc = words_and_star(&mut e, &mut ws);
        let objs = objects(&mut e, &mut ws, doc);
        let px = ws.documents()[1]
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == vector_beside::SHEET_PICTURE)
            .unwrap()
            .offset
            .0 as i64;
        let letters: Vec<u32> = objs
            .iter()
            .filter(|o| o.2 < px + 220 && o.1.to_uppercase().starts_with("#2"))
            .map(|o| o.0)
            .collect();
        let star: Vec<u32> = objs
            .iter()
            .filter(|o| o.2 >= px + 220)
            .map(|o| o.0)
            .collect();
        assert!(letters.len() >= 4 && !star.is_empty(), "{objs:?}");
        // The letters drawn as shapes, even with force: refused, with vector.text_line.
        let refused = e.session(&mut ws).execute(CommandCall::new(
            "vector.draw",
            json!({"doc": doc, "objects": letters, "name": "Chữ", "force": true}),
        ));
        let err = refused.unwrap_err();
        let hint = err.hint.as_ref().unwrap();
        assert_eq!(hint["gate"], "is_text", "{err:?}");
        assert_eq!(hint["calls"][0]["command"], "vector.text_line", "{err:?}");
        // Ink traced over them: refused too.
        let refused = e.session(&mut ws).execute(CommandCall::new(
            "vector.trace",
            json!({"doc": doc, "mode": "ink",
                "rect": {"x": px, "y": 0, "w": 215, "h": 400}}),
        ));
        assert_eq!(refused.unwrap_err().hint.unwrap()["gate"], "is_text");
        // The star is drawn.
        run(
            &mut e,
            &mut ws,
            "vector.draw",
            json!({"doc": doc, "objects": star, "name": "Sao"}),
        );
    }

    /// vector.check on a sheet: the drawing over the picture it redraws,
    /// its text counted, the places not drawn told (plan M0.3).
    #[test]
    fn a_check_on_a_sheet_compares_the_drawing_with_its_picture() {
        let mut e = Engine::new(super::super::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        let doc = words_and_star(&mut e, &mut ws);
        let objs = objects(&mut e, &mut ws, doc);
        let px = ws.documents()[1]
            .canvas
            .layer_stack
            .layers
            .iter()
            .find(|l| l.name == vector_beside::SHEET_PICTURE)
            .unwrap()
            .offset;
        let star: Vec<u32> = objs
            .iter()
            .filter(|o| o.2 >= i64::from(px.0) + 220)
            .map(|o| o.0)
            .collect();
        run(
            &mut e,
            &mut ws,
            "vector.draw",
            json!({"doc": doc, "objects": star, "name": "Sao"}),
        );
        // The star alone: the words are not drawn yet, and said so.
        let half = run(&mut e, &mut ws, "vector.check", json!({"doc": doc}));
        let first = &half["uncovered"][0];
        assert!(
            first["x"].as_i64().unwrap() < i64::from(px.0) + 220,
            "{half}"
        );
        // The words set as text, where they are on the picture.
        run(
            &mut e,
            &mut ws,
            "text.add",
            json!({"doc": doc, "text": "GIA 50K", "x": px.0 + 10, "y": px.1 + 30,
                "sizePx": 48, "font": "Arial", "bold": true, "color": "#202020"}),
        );
        let whole = run(&mut e, &mut ws, "vector.check", json!({"doc": doc}));
        assert!(
            whole["percent"].as_f64().unwrap() > half["percent"].as_f64().unwrap() + 5.0,
            "{half}\n{whole}"
        );
        assert!(whole["percent"].as_f64().unwrap() >= 95.0, "{whole}");
    }
}
