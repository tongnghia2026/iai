//! `vector.fill_template`: a page rebuilt with real text (a price list, a
//! menu, a notice) used as a template: its words changed by a list of
//! "find → put", typed or from a spreadsheet of two columns, every line
//! keeping its font, size, colour and alignment (Chặng 3: next month's
//! prices by filling data, not by redrawing).

use iai_doc::layer::LayerType;
use iai_doc::model::text::TextAlign;
use iai_engine::{CmdError, Command, CommandMeta, Effect, ErrorCode, Plan, Session, Validate};
use iai_history::command::LayerStructureCommand;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Field {
    /// The words to find in the page's text (a price, a date, a name).
    #[schemars(length(min = 1, max = 400))]
    pub find: String,
    /// What to put in their place.
    #[schemars(length(max = 400))]
    pub put: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FillParams {
    /// Document id (see `doc.list`); the document shown when omitted.
    pub doc: Option<u32>,
    /// The changes, in order.
    #[serde(default)]
    #[schemars(length(max = 500))]
    pub fields: Vec<Field>,
    /// Or a spreadsheet (.xlsx / .xls / .ods / .csv): its first column what
    /// to find, its second what to put (the first row is a header).
    pub file: Option<String>,
    /// Find whole lines only (a line equal to `find`), not words inside.
    #[serde(default)]
    pub whole_lines: bool,
}

impl Validate for FillParams {
    fn validate(&self) -> Result<(), CmdError> {
        if self.fields.is_empty() && self.file.is_none() {
            return Err(CmdError::bad_param("fields", "some changes, or a file"));
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub layer: u32,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Filled {
    pub changed: Vec<Changed>,
    /// What was not found anywhere on the page.
    pub not_found: Vec<String>,
}

static FILL: CommandMeta = CommandMeta {
    id: "vector.fill_template",
    label_vi: "Điền lại mẫu",
    label_en: "Fill Template",
    doc: "Use the page as a template: change its text by a list of {find, put} (or a \
          spreadsheet of two columns, find | put) — new prices, a new date, another name — every \
          text layer keeping its font, size, colour, and its left / centre / right alignment as \
          the words grow or shrink. Says what changed and what was not found. One undo step.",
    effects: &[Effect::Edit, Effect::ReadFiles],
    featured: false,
};

pub struct FillTemplateCmd;

/// `text` with every `find` put in its place (whole lines only when
/// `whole`).
fn replaced(text: &str, fields: &[Field], whole: bool, found: &mut [bool]) -> String {
    if whole {
        return text
            .split('\n')
            .map(
                |line| match fields.iter().position(|f| line.trim() == f.find.trim()) {
                    Some(k) => {
                        found[k] = true;
                        fields[k].put.clone()
                    }
                    None => line.to_string(),
                },
            )
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut out = text.to_string();
    for (k, f) in fields.iter().enumerate() {
        if out.contains(&f.find) {
            found[k] = true;
            out = out.replace(&f.find, &f.put);
        }
    }
    out
}

impl Command for FillTemplateCmd {
    type Params = FillParams;
    type Output = Filled;
    fn meta(&self) -> &'static CommandMeta {
        &FILL
    }
    fn plan(&self, s: &mut Session<'_>, p: FillParams) -> Result<Plan<Filled>, CmdError> {
        let mut fields = p.fields.clone();
        if let Some(f) = &p.file {
            let t =
                iai_layout::mail_merge::read_data_file(std::path::Path::new(f)).map_err(|e| {
                    CmdError::bad_param("file", "a spreadsheet that opens").vi(e.to_string())
                })?;
            for row in t.rows {
                if let (Some(find), Some(put)) = (row.first(), row.get(1))
                    && !find.trim().is_empty()
                {
                    fields.push(Field {
                        find: find.clone(),
                        put: put.clone(),
                    });
                }
            }
        }
        if fields.is_empty() {
            return Err(
                CmdError::new(ErrorCode::BadParams, "nothing to change").vi("Không có gì để thay")
            );
        }
        let doc = s.doc_id(p.doc)?;
        let canvas = s.canvas_mut(Some(doc))?;
        let (cw, ch) = (canvas.width, canvas.height);
        let mut found = vec![false; fields.len()];
        // What each text layer becomes.
        let mut plans = Vec::new();
        for (i, l) in canvas.layer_stack.layers.iter().enumerate() {
            let LayerType::Text(td) = &l.layer_type else {
                continue;
            };
            let after = replaced(&td.content, &fields, p.whole_lines, &mut found);
            if after != td.content {
                plans.push((i, l.id, td.clone(), after));
            }
        }
        let mut cmd =
            LayerStructureCommand::capture_before("Điền lại mẫu", &canvas.layer_stack, cw, ch);
        let mut changed = Vec::new();
        for (i, id, td, after) in plans {
            let (old_off, old_w) = {
                let l = &canvas.layer_stack.layers[i];
                (l.offset, l.width as i32)
            };
            let old_delta = iai_text::text::rasterize_placed(&td).map_or((0, 0), |(_, d)| d);
            let origin = (old_off.0 - old_delta.0, old_off.1 - old_delta.1);
            let mut new_td = td.clone();
            new_td.content = after.clone();
            iai_canvas::canvas::text_layer::rasterize_into_layer(canvas, i, origin, new_td);
            // Kept where its alignment holds it: its centre, or its right edge.
            let l = &mut canvas.layer_stack.layers[i];
            let new_w = l.width as i32;
            let shift = match td.align {
                TextAlign::Left => 0,
                TextAlign::Center => (old_w - new_w) / 2,
                TextAlign::Right => old_w - new_w,
            };
            if shift != 0 && td.path.is_none() {
                l.offset.0 += shift;
            }
            changed.push(Changed {
                layer: id,
                before: td.content.clone(),
                after,
            });
        }
        cmd.capture_after(&canvas.layer_stack, cw, ch);
        if !changed.is_empty() {
            canvas.record(Box::new(cmd));
            canvas.layer_revision = canvas.layer_revision.saturating_add(1);
            canvas.flatten_full();
        }
        let not_found = fields
            .iter()
            .zip(&found)
            .filter(|(_, f)| !**f)
            .map(|(f, _)| f.find.clone())
            .collect();
        s.notice(
            format!("Đã thay {} lớp chữ", changed.len()),
            format!("{} text layers changed", changed.len()),
        );
        Ok(Plan::Done(Filled { changed, not_found }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iai_engine::{CommandCall, Engine, HeadlessWorkspace, Policy, Reply, Source, Workspace};
    use serde_json::{Value, json};

    fn run(e: &mut Engine, ws: &mut HeadlessWorkspace, cmd: &str, args: Value) -> Value {
        match e.session(ws).execute(CommandCall::new(cmd, args)) {
            Ok(Reply::Done { result, .. }) => result,
            other => panic!("{cmd}: {other:?}"),
        }
    }

    #[test]
    fn prices_change_and_text_keeps_its_look() {
        let mut e = Engine::new(crate::pro::cmds::registry(), Source::Test, Policy::all());
        let mut ws = HeadlessWorkspace::new();
        run(
            &mut e,
            &mut ws,
            "file.new",
            json!({"widthPx": 400, "heightPx": 200}),
        );
        run(
            &mut e,
            &mut ws,
            "text.add",
            json!({"text": "Phở bò 45.000đ", "x": 20, "y": 20, "sizePx": 30, "color": "#C00000"}),
        );
        run(
            &mut e,
            &mut ws,
            "text.add",
            json!({"text": "Ngày 01/11", "x": 20, "y": 100, "sizePx": 24, "color": "#000000"}),
        );
        let r = run(
            &mut e,
            &mut ws,
            "vector.fill_template",
            json!({"fields": [
                {"find": "45.000", "put": "50.000"},
                {"find": "01/11", "put": "01/12"},
                {"find": "Bún chả", "put": "Bún riêu"}
            ]}),
        );
        assert_eq!(r["changed"].as_array().map(Vec::len), Some(2));
        assert_eq!(r["notFound"], json!(["Bún chả"]));
        let texts: Vec<(String, [u8; 4], f32)> = ws.documents_mut()[0]
            .canvas
            .layer_stack
            .layers
            .iter()
            .filter_map(|l| match &l.layer_type {
                LayerType::Text(t) => Some((t.content.clone(), t.color, t.font_px)),
                _ => None,
            })
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.0 == "Phở bò 50.000đ" && t.1 == [0xC0, 0, 0, 255])
        );
        assert!(texts.iter().any(|t| t.0 == "Ngày 01/12"));
        // One undo puts it all back.
        run(&mut e, &mut ws, "edit.undo", json!({}));
        let back =
            ws.documents_mut()[0].canvas.layer_stack.layers.iter().any(
                |l| matches!(&l.layer_type, LayerType::Text(t) if t.content == "Phở bò 45.000đ"),
            );
        assert!(back);
        assert!(
            replaced(
                "a\nb",
                &[Field {
                    find: "b".into(),
                    put: "c".into()
                }],
                true,
                &mut [false]
            ) == "a\nc"
        );
    }
}
