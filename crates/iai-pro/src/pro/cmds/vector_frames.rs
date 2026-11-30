//! `vector.frames`: the frames, rules and ruled grids of the picture being
//! redrawn, measured (colour, line width, dashes or dots, corner), each
//! with the vector.build call that draws it. A dashed frame is dozens of
//! small objects to vector.objects, so the agent saw none and guessed
//! (09/11, third try: an orange dashed frame redrawn solid black).

use iai_engine::cmds::common::{Bounds, RectPx};
use iai_engine::{CmdError, Command, CommandMeta, Effect, Plan, Session, Validate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::trace::frames::{self, Frame, Grid, Rule};

use super::vector_draw::{hex, r1};
use super::vector_trace::{area, page_pixels, source_index};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FramesParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The picture layer; as for vector.objects when omitted.
    pub source: Option<u32>,
    /// Only this part of the page.
    pub rect: Option<RectPx>,
}

impl Validate for FramesParams {}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FrameFound {
    /// The box the line's middle runs round.
    pub bounds: Bounds,
    pub color: String,
    pub stroke_width: f32,
    /// "solid", "dashed" or "dotted".
    pub line: String,
    /// Dash and gap, pixels, as measured (dashed or dotted).
    pub dash: Option<[f32; 2]>,
    pub corner: f32,
    /// The vector.build call that draws it: add "name" (and "group").
    pub build: Value,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleFound {
    /// Where it starts and ends (its middle).
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub color: String,
    pub stroke_width: f32,
    pub line: String,
    pub dash: Option<[f32; 2]>,
    pub build: Value,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GridFound {
    pub bounds: Bounds,
    /// Its lines across (y) and down (x).
    pub rows: Vec<f32>,
    pub columns: Vec<f32>,
    pub color: String,
    pub stroke_width: f32,
    /// Its boldest lines' colour and width (an exercise book's every
    /// fifth line).
    pub bold_color: String,
    pub bold_stroke_width: f32,
    /// The vector.build call that draws all its lines as one layer, in
    /// the commonest colour and width (go over the bold ones with a
    /// second grid of just those, when they differ).
    pub build: Value,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FramesOut {
    pub frames: Vec<FrameFound>,
    pub grids: Vec<GridFound>,
    /// Lines that are part of no frame or grid, the longest first (at
    /// most 40): rules, dotted lines to write on, underlines.
    pub rules: Vec<RuleFound>,
}

static FRAMES: CommandMeta = CommandMeta {
    id: "vector.frames",
    label_vi: "Đo khung và đường kẻ",
    label_en: "Find Frames and Rules",
    doc: "Find the frames (boxes drawn with a line: solid, dashed or dotted, round-cornered), \
          ruled grids (an exercise book's lines, a table's) and straight rules of the picture \
          being redrawn, read off its pixels: each with its colour, line width, dash and gap, \
          corner, and the vector.build call that draws it as measured (add \"name\"). Use these \
          instead of guessing a frame's colour or kind by eye. Changes nothing.",
    effects: &[Effect::Query],
    featured: false,
};

pub struct FramesCmd;

fn line_kind(dash: Option<(f32, f32)>, dotted: bool) -> &'static str {
    match (dash, dotted) {
        (None, _) => "solid",
        (Some(_), true) => "dotted",
        (Some(_), false) => "dashed",
    }
}

/// vector.build's "dash": as measured for dashes; for dots one pixel and
/// the rest of the step (they are drawn with round ends as wide as the
/// line).
fn build_dash(dash: Option<(f32, f32)>, dotted: bool) -> Option<[f32; 2]> {
    dash.map(|(d, g)| {
        if dotted {
            [1.0, r1((d + g - 1.0).max(1.0))]
        } else {
            [r1(d), r1(g)]
        }
    })
}

pub(super) fn frame_out(doc: u32, f: &Frame) -> FrameFound {
    let width = r1(f.width.max(0.5));
    let mut args = json!({
        "doc": doc, "kind": "rect",
        "x": r1(f.x0), "y": r1(f.y0), "w": r1(f.x1 - f.x0), "h": r1(f.y1 - f.y0),
        "corner": r1(f.corner), "stroke": hex(f.rgb), "strokeWidth": width,
        "name": "<its name>",
    });
    if let Some(d) = build_dash(f.dash, f.dotted) {
        args["dash"] = json!(d);
    }
    FrameFound {
        bounds: Bounds {
            x: f.x0.round() as i32,
            y: f.y0.round() as i32,
            w: (f.x1 - f.x0).round().max(1.0) as u32,
            h: (f.y1 - f.y0).round().max(1.0) as u32,
        },
        color: hex(f.rgb),
        stroke_width: width,
        line: line_kind(f.dash, f.dotted).to_string(),
        dash: f.dash.map(|(d, g)| [r1(d), r1(g)]),
        corner: r1(f.corner),
        build: json!({"command": "vector.build", "args": args}),
    }
}

pub(super) fn rule_out(doc: u32, r: &Rule) -> RuleFound {
    let ((x0, y0), (x1, y1)) = if r.vertical {
        ((r.at, r.from), (r.at, r.to))
    } else {
        ((r.from, r.at), (r.to, r.at))
    };
    let width = r1(r.width.max(0.5));
    let mut args = json!({
        "doc": doc, "kind": "line",
        "x": r1(x0), "y": r1(y0), "w": r1(x1 - x0), "h": r1(y1 - y0),
        "stroke": hex(r.rgb), "strokeWidth": width, "name": "<its name>",
    });
    if let Some(d) = build_dash(r.dash, r.dotted) {
        args["dash"] = json!(d);
    }
    RuleFound {
        from: [r1(x0), r1(y0)],
        to: [r1(x1), r1(y1)],
        color: hex(r.rgb),
        stroke_width: width,
        line: line_kind(r.dash, r.dotted).to_string(),
        dash: r.dash.map(|(d, g)| [r1(d), r1(g)]),
        build: json!({"command": "vector.build", "args": args}),
    }
}

pub(super) fn grid_out(doc: u32, g: &Grid) -> GridFound {
    let r1s = |v: &[f32]| v.iter().map(|x| r1(*x)).collect::<Vec<f32>>();
    let width = r1(g.width.max(0.5));
    GridFound {
        bounds: Bounds {
            x: g.x0.round() as i32,
            y: g.y0.round() as i32,
            w: (g.x1 - g.x0).round().max(1.0) as u32,
            h: (g.y1 - g.y0).round().max(1.0) as u32,
        },
        rows: r1s(&g.rows),
        columns: r1s(&g.columns),
        color: hex(g.rgb),
        stroke_width: width,
        bold_color: hex(g.bold_rgb),
        bold_stroke_width: r1(g.bold_width.max(0.5)),
        build: json!({"command": "vector.build", "args": {
            "doc": doc, "kind": "grid",
            "x": r1(g.x0), "y": r1(g.y0), "w": r1(g.x1 - g.x0), "h": r1(g.y1 - g.y0),
            "rows": r1s(&g.rows), "columns": r1s(&g.columns),
            "stroke": hex(g.rgb), "strokeWidth": width, "name": "<its name>",
        }}),
    }
}

impl Command for FramesCmd {
    type Params = FramesParams;
    type Output = FramesOut;
    fn meta(&self) -> &'static CommandMeta {
        &FRAMES
    }
    fn plan(&self, s: &mut Session<'_>, p: FramesParams) -> Result<Plan<FramesOut>, CmdError> {
        let doc = s.doc_id(p.doc)?;
        let (page, scan, w) = {
            let canvas = s.canvas(Some(doc))?;
            let idx = source_index(canvas, p.source)?;
            (
                page_pixels(canvas, idx),
                area(canvas, p.rect)?,
                canvas.width,
            )
        };
        let found = frames::find(&page, w, scan);
        let mut rules: Vec<&Rule> = found.rules.iter().collect();
        rules.sort_by(|a, b| (b.to - b.from).total_cmp(&(a.to - a.from)));
        rules.truncate(40);
        Ok(Plan::Done(FramesOut {
            frames: found.frames.iter().map(|f| frame_out(doc, f)).collect(),
            grids: found.grids.iter().map(|g| grid_out(doc, g)).collect(),
            rules: rules.into_iter().map(|r| rule_out(doc, r)).collect(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source};
    use serde_json::{Value, json};

    fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
        match e.session(ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        }
    }

    /// A dashed orange frame drawn by vector.build is found as drawn, and
    /// its build call draws it again.
    #[test]
    fn a_dashed_frame_drawn_is_found_with_its_build() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Agent, Policy::agent());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 400, "heightPx": 240}),
        );
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"kind": "rect", "x": 40, "y": 50, "w": 300, "h": 120,
                   "corner": 12, "stroke": "#F08C3C", "strokeWidth": 2.5, "dash": [9, 5],
                   "name": "Khung"}),
        );
        run(
            &mut e,
            &mut ws,
            "vector.build",
            json!({"kind": "line", "x": 40, "y": 210, "w": 300, "h": 0,
                   "stroke": "#202020", "strokeWidth": 2, "name": "Đường kẻ"}),
        );
        run(&mut e, &mut ws, "layer.flatten", json!({}));
        let out = run(&mut e, &mut ws, "vector.frames", json!({}));
        let frames = out["frames"].as_array().unwrap();
        assert_eq!(frames.len(), 1, "{out}");
        let f = &frames[0];
        assert_eq!(f["line"], "dashed", "{f}");
        let b = &f["bounds"];
        for (k, want) in [("x", 40.0), ("y", 50.0), ("w", 300.0), ("h", 120.0)] {
            assert!((b[k].as_f64().unwrap() - want).abs() <= 1.5, "{k}: {f}");
        }
        let dash = f["dash"].as_array().unwrap();
        let step = dash[0].as_f64().unwrap() + dash[1].as_f64().unwrap();
        assert!((step - 14.0).abs() <= 1.5, "{f}");
        assert!(
            (f["strokeWidth"].as_f64().unwrap() - 2.5).abs() <= 0.8,
            "{f}"
        );
        assert_eq!(f["build"]["args"]["kind"], "rect");
        let rules = out["rules"].as_array().unwrap();
        assert!(
            rules
                .iter()
                .any(|r| r["line"] == "solid"
                    && (r["from"][1].as_f64().unwrap() - 210.0).abs() <= 1.5),
            "{out}"
        );
        // The build call draws.
        let mut args = f["build"]["args"].clone();
        args["name"] = json!("Khung vẽ lại");
        run(&mut e, &mut ws, "vector.build", args);
    }
}
