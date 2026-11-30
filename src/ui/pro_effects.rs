//! «Hiệu ứng thiết kế»: the designer's commands the AI uses for
//! «Vẽ lại thành vector», on the Object menu for the user too — glow,
//! shadow, extrude, fade, gradient, round corners, knife, grid, blend and
//! table. One small window; it only sends engine commands (no `UiActions`
//! field), its state in egui's memory.

use super::intent::UiActions;
use super::viewmodel::UiData;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Effect {
    #[default]
    Glow,
    Shadow,
    Extrude,
    Fade,
    Gradient,
    Round,
    Knife,
    Grid,
    Scatter,
    Blend,
    Envelope,
    Table,
    Template,
}

impl Effect {
    pub const ALL: [Effect; 13] = [
        Effect::Glow,
        Effect::Shadow,
        Effect::Extrude,
        Effect::Fade,
        Effect::Gradient,
        Effect::Round,
        Effect::Knife,
        Effect::Grid,
        Effect::Scatter,
        Effect::Blend,
        Effect::Envelope,
        Effect::Table,
        Effect::Template,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Effect::Glow => "Phát sáng…",
            Effect::Shadow => "Đổ bóng…",
            Effect::Extrude => "Nổi khối…",
            Effect::Fade => "Mờ dần…",
            Effect::Gradient => "Tô chuyển màu…",
            Effect::Round => "Bo góc…",
            Effect::Knife => "Dao cắt…",
            Effect::Grid => "Lặp thành lưới…",
            Effect::Scatter => "Rải hình theo đường…",
            Effect::Blend => "Chuyển dần giữa hai hình…",
            Effect::Envelope => "Uốn theo khung…",
            Effect::Table => "Kẻ bảng…",
            Effect::Template => "Điền lại mẫu (đổi giá, ngày…)…",
        }
    }
}

#[derive(Clone)]
struct Form {
    open: bool,
    effect: Effect,
    color: [u8; 3],
    color2: [u8; 3],
    size: f32,
    strength: f32,
    inner: bool,
    dx: f32,
    dy: f32,
    blur: f32,
    opacity: f32,
    shade: bool,
    radial: bool,
    from_picture: bool,
    radius: f32,
    vertical: bool,
    gap: f32,
    columns: u32,
    rows: u32,
    stagger: bool,
    steps: u32,
    table_rows: u32,
    table_cols: u32,
    pasted: String,
    file: String,
    merge: String,
    header: bool,
    stripes: bool,
    /// Which bend «Uốn theo khung» makes (an index into `BENDS`).
    bend: usize,
}

/// The bends of «Uốn theo khung»: the engine's name and the menu's.
const BENDS: [(&str, &str); 8] = [
    ("arch", "Vòm"),
    ("bulge", "Phồng giữa"),
    ("squeeze", "Bóp giữa"),
    ("wave", "Sóng"),
    ("flag", "Cờ bay"),
    ("arc_top", "Cong mép trên"),
    ("arc_bottom", "Cong mép dưới"),
    ("taper", "Thu nhỏ phía trên"),
];

impl Default for Form {
    fn default() -> Self {
        Self {
            open: false,
            effect: Effect::Glow,
            color: [255, 220, 120],
            color2: [200, 30, 30],
            size: 12.0,
            strength: 0.8,
            inner: false,
            dx: 6.0,
            dy: 8.0,
            blur: 6.0,
            opacity: 0.45,
            shade: true,
            radial: false,
            from_picture: false,
            radius: 6.0,
            vertical: false,
            gap: 0.0,
            columns: 3,
            rows: 2,
            stagger: false,
            steps: 5,
            table_rows: 4,
            table_cols: 3,
            pasted: String::new(),
            file: String::new(),
            merge: String::new(),
            header: true,
            stripes: true,
            bend: 0,
        }
    }
}

fn id() -> egui::Id {
    egui::Id::new("pro_design_effects")
}

/// Open the window on `effect` (from the Object menu).
pub fn open(ctx: &egui::Context, effect: Effect) {
    ctx.data_mut(|d| {
        let f = d.get_temp_mut_or_default::<Form>(id());
        f.open = true;
        f.effect = effect;
    });
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

/// Cells pasted from Excel (tab between cells) or typed with `;`.
fn parse_cells(text: &str) -> Vec<Vec<String>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let sep = if l.contains('\t') { '\t' } else { ';' };
            l.split(sep).map(|c| c.trim().to_string()).collect()
        })
        .collect()
}

/// «cũ => mới» lines (or two cells pasted from a spreadsheet) as
/// `{find, put}` changes.
fn parse_changes(text: &str) -> Vec<serde_json::Value> {
    text.lines()
        .filter_map(|l| {
            let (a, b) = l.split_once("=>").or_else(|| l.split_once('\t'))?;
            let (a, b) = (a.trim(), b.trim());
            (!a.is_empty()).then(|| serde_json::json!({"find": a, "put": b}))
        })
        .collect()
}

/// Merges typed as «dòng,cột,số dòng,số cột» (counting from 1), several
/// split by `;`.
fn parse_merges(text: &str) -> Vec<[usize; 4]> {
    text.split(';')
        .filter_map(|m| {
            let v: Vec<usize> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 4 && v[0] >= 1 && v[1] >= 1)
                .then(|| [v[0] - 1, v[1] - 1, v[2].max(1), v[3].max(1)])
        })
        .collect()
}

fn num(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::DragValue::new(v).range(range).speed(0.5));
    });
}

/// Draw the window when it is open.
pub fn show(ctx: &egui::Context, data: &UiData, actions: &mut UiActions) {
    let mut f = ctx.data(|d| d.get_temp::<Form>(id()).unwrap_or_default());
    if !f.open {
        return;
    }
    let layers = &data.layers;
    let active = layers.active_layer_idx;
    let kind = layers.layer_types.get(active).map(String::as_str);
    let shape_ok = matches!(kind, Some("Shape" | "Path" | "Text"));
    let picked: Vec<u32> = (0..layers.layer_count)
        .filter(|&i| layers.layer_selected.get(i).copied().unwrap_or(false))
        .filter(|&i| {
            layers
                .layer_types
                .get(i)
                .is_some_and(|t| t == "Shape" || t == "Path")
        })
        .filter_map(|i| layers.layer_ids.get(i).copied())
        .collect();
    let mut open = true;
    let mut apply = false;
    egui::Window::new("Hiệu ứng thiết kế")
        .open(&mut open)
        .resizable(false)
        .collapsible(false)
        .show(ctx, |ui| {
            egui::ComboBox::from_id_salt("pro_effect_kind")
                .selected_text(f.effect.label().trim_end_matches('…'))
                .show_ui(ui, |ui| {
                    for e in Effect::ALL {
                        ui.selectable_value(&mut f.effect, e, e.label().trim_end_matches('…'));
                    }
                });
            ui.separator();
            let needs = match f.effect {
                Effect::Table | Effect::Template => None,
                Effect::Blend => (picked.len() != 2).then_some("Chọn đúng hai hình."),
                Effect::Scatter => (picked.len() != 2)
                    .then_some("Chọn hai lớp: hình mẫu (lớp đang chọn) và đường để rải lên."),
                _ => (!shape_ok).then_some("Chọn một hình hoặc lớp chữ trước."),
            };
            match f.effect {
                Effect::Glow => {
                    ui.horizontal(|ui| {
                        ui.label("Màu");
                        ui.color_edit_button_srgb(&mut f.color);
                    });
                    num(ui, "Độ lan (px)", &mut f.size, 1.0..=400.0);
                    ui.horizontal(|ui| {
                        ui.label("Độ sáng");
                        ui.add(egui::Slider::new(&mut f.strength, 0.05..=1.0));
                    });
                    ui.checkbox(&mut f.inner, "Sáng bên trong hình");
                }
                Effect::Shadow => {
                    ui.horizontal(|ui| {
                        ui.label("Màu");
                        ui.color_edit_button_srgb(&mut f.color);
                    });
                    num(ui, "Lệch ngang (px)", &mut f.dx, -500.0..=500.0);
                    num(ui, "Lệch dọc (px)", &mut f.dy, -500.0..=500.0);
                    num(ui, "Độ nhòe (px)", &mut f.blur, 0.0..=200.0);
                    ui.horizontal(|ui| {
                        ui.label("Độ đậm");
                        ui.add(egui::Slider::new(&mut f.opacity, 0.05..=1.0));
                    });
                }
                Effect::Extrude => {
                    num(ui, "Sâu ngang (px)", &mut f.dx, -500.0..=500.0);
                    num(ui, "Sâu dọc (px)", &mut f.dy, -500.0..=500.0);
                    ui.checkbox(&mut f.shade, "Tối dần về phía sau");
                }
                Effect::Fade => {
                    ui.radio_value(&mut f.radial, false, "Từ trên xuống");
                    ui.radio_value(&mut f.radial, true, "Từ giữa ra");
                }
                Effect::Gradient => {
                    ui.radio_value(&mut f.radial, false, "Trái sang phải");
                    ui.radio_value(&mut f.radial, true, "Từ giữa ra");
                    ui.checkbox(&mut f.from_picture, "Lấy màu từ ảnh bên dưới");
                    if !f.from_picture {
                        ui.horizontal(|ui| {
                            ui.label("Màu");
                            ui.color_edit_button_srgb(&mut f.color);
                            ui.color_edit_button_srgb(&mut f.color2);
                        });
                    }
                }
                Effect::Round => num(ui, "Bán kính góc (px)", &mut f.radius, 0.5..=2000.0),
                Effect::Knife => {
                    ui.radio_value(&mut f.vertical, false, "Cắt ngang giữa hình");
                    ui.radio_value(&mut f.vertical, true, "Cắt dọc giữa hình");
                    num(ui, "Tách xa nhau (px)", &mut f.gap, 0.0..=500.0);
                }
                Effect::Grid => {
                    ui.horizontal(|ui| {
                        ui.label("Số cột");
                        ui.add(egui::DragValue::new(&mut f.columns).range(1..=100));
                        ui.label("Số dòng");
                        ui.add(egui::DragValue::new(&mut f.rows).range(1..=100));
                    });
                    num(ui, "Bước ngang (px)", &mut f.dx, -5000.0..=5000.0);
                    num(ui, "Bước dọc (px)", &mut f.dy, -5000.0..=5000.0);
                    ui.checkbox(&mut f.stagger, "So le (kiểu gạch, tổ ong)");
                }
                Effect::Scatter => {
                    ui.horizontal(|ui| {
                        ui.label("Số hình");
                        ui.add(egui::DragValue::new(&mut f.steps).range(2..=500));
                    });
                    ui.checkbox(&mut f.shade, "Xoay theo hướng đường");
                    ui.small("Lớp đang chọn là hình mẫu; lớp kia là đường.");
                }
                Effect::Blend => {
                    ui.horizontal(|ui| {
                        ui.label("Số hình ở giữa");
                        ui.add(egui::DragValue::new(&mut f.steps).range(1..=200));
                    });
                }
                Effect::Template => {
                    ui.label("Mỗi dòng: chữ cũ => chữ mới (hoặc dán hai cột từ Excel):");
                    ui.add(
                        egui::TextEdit::multiline(&mut f.pasted)
                            .hint_text("45.000 => 50.000")
                            .desired_rows(6)
                            .desired_width(320.0),
                    );
                }
                Effect::Envelope => {
                    for (i, (_, label)) in BENDS.iter().enumerate() {
                        ui.radio_value(&mut f.bend, i, *label);
                    }
                    ui.horizontal(|ui| {
                        ui.label("Độ uốn");
                        ui.add(egui::Slider::new(&mut f.strength, -1.0..=1.0));
                    });
                    ui.small("Lớp chữ sẽ thành đường cong.");
                }
                Effect::Table => {
                    ui.label("Dán ô từ Excel (hoặc gõ, mỗi dòng một hàng, ô cách nhau dấu ;):");
                    ui.add(
                        egui::TextEdit::multiline(&mut f.pasted)
                            .desired_rows(5)
                            .desired_width(320.0),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Mở file Excel / CSV…").clicked()
                            && let Some(p) = rfd::FileDialog::new()
                                .add_filter("Bảng tính", &["xlsx", "xls", "ods", "csv"])
                                .pick_file()
                        {
                            f.file = p.to_string_lossy().into_owned();
                        }
                        if !f.file.is_empty() && ui.small_button("Bỏ file").clicked() {
                            f.file.clear();
                        }
                    });
                    if !f.file.is_empty() {
                        ui.small(&f.file);
                    } else if f.pasted.trim().is_empty() {
                        ui.horizontal(|ui| {
                            ui.label("Bảng trống: số dòng");
                            ui.add(egui::DragValue::new(&mut f.table_rows).range(1..=200));
                            ui.label("số cột");
                            ui.add(egui::DragValue::new(&mut f.table_cols).range(1..=30));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label("Gộp ô");
                        ui.add(
                            egui::TextEdit::singleline(&mut f.merge)
                                .hint_text("dòng,cột,số dòng,số cột ; …")
                                .desired_width(200.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut f.header, "Dòng tiêu đề");
                        ui.color_edit_button_srgb(&mut f.color2);
                        ui.checkbox(&mut f.stripes, "Sọc xen kẽ");
                    });
                }
            }
            ui.add_space(4.0);
            if let Some(why) = needs {
                ui.small(why);
            }
            apply = ui
                .add_enabled(needs.is_none(), egui::Button::new("Áp dụng"))
                .clicked();
        });
    if apply {
        send(&f, data, &picked, actions);
    }
    f.open = open;
    ctx.data_mut(|d| d.insert_temp(id(), f));
}

fn send(f: &Form, data: &UiData, picked: &[u32], actions: &mut UiActions) {
    use serde_json::json;
    let ids = &data.layers.layer_ids;
    let at = data.layers.active_layer_idx;
    let kind = if f.radial { "radial" } else { "linear" };
    match f.effect {
        Effect::Glow => actions.run_on_layer(
            ids,
            at,
            "vector.glow",
            json!({"color": hex(f.color), "size": f.size, "strength": f.strength,
                   "inner": f.inner}),
        ),
        Effect::Shadow => actions.run_on_layer(
            ids,
            at,
            "vector.shadow",
            json!({"offset": [f.dx, f.dy], "blur": f.blur, "color": hex(f.color),
                   "opacity": f.opacity}),
        ),
        Effect::Extrude => actions.run_on_layer(
            ids,
            at,
            "vector.extrude",
            json!({"depth": [f.dx, f.dy], "shade": f.shade}),
        ),
        Effect::Fade => actions.run_on_layer(ids, at, "vector.fade", json!({"kind": kind})),
        Effect::Gradient => {
            let mut args = json!({"kind": kind});
            if !f.from_picture {
                args["colors"] = json!([hex(f.color), hex(f.color2)]);
            }
            actions.run_on_layer(ids, at, "vector.gradient", args);
        }
        Effect::Round => {
            actions.run_on_layer(ids, at, "vector.round_corners", json!({"radius": f.radius}))
        }
        Effect::Knife => actions.run_on_layer(
            ids,
            at,
            "vector.knife",
            json!({"vertical": f.vertical, "gap": f.gap}),
        ),
        Effect::Grid => actions.run_on_layer(
            ids,
            at,
            "vector.grid",
            json!({"columns": f.columns, "rows": f.rows, "dx": f.dx, "dy": f.dy,
                   "stagger": f.stagger}),
        ),
        Effect::Scatter => {
            let motif = ids.get(at).copied();
            if let (Some(m), [a, b]) = (motif, picked) {
                let along = if *a == m { *b } else { *a };
                actions.run(
                    "vector.scatter",
                    json!({"layer": m, "along": along, "count": f.steps, "rotate": f.shade}),
                );
            }
        }
        Effect::Blend => {
            if let [a, b] = picked {
                actions.run(
                    "vector.blend",
                    json!({"from": a, "to": b, "steps": f.steps}),
                );
            }
        }
        Effect::Template => {
            let fields = parse_changes(&f.pasted);
            if !fields.is_empty() {
                actions.run("vector.fill_template", json!({"fields": fields}));
            }
        }
        Effect::Envelope => actions.run_on_layer(
            ids,
            at,
            "vector.envelope",
            json!({"kind": BENDS.get(f.bend).map_or("arch", |b| b.0), "amount": f.strength}),
        ),
        Effect::Table => {
            let (cw, ch) = (data.doc.canvas_w as f32, data.doc.canvas_h as f32);
            let cells = parse_cells(&f.pasted);
            let rows = if !f.file.is_empty() {
                // Unknown until read: a row about 1/20 of the page.
                10.0
            } else if cells.is_empty() {
                f.table_rows as f32
            } else {
                cells.len() as f32
            };
            let w = cw * 0.8;
            let h = (rows * ch / 20.0).min(ch * 0.9);
            let mut args = json!({
                "x": cw * 0.1, "y": (ch - h) / 2.0, "w": w, "h": h,
                "rules": "#333333",
            });
            if !f.file.is_empty() {
                args["file"] = json!(f.file);
            } else if cells.is_empty() {
                let blank =
                    vec![vec![" ".to_string(); f.table_cols as usize]; f.table_rows as usize];
                args["cells"] = json!(blank);
            } else {
                args["cells"] = json!(cells);
            }
            let merges = parse_merges(&f.merge);
            if !merges.is_empty() {
                args["merge"] = json!(merges);
            }
            if f.header {
                args["headerFill"] = json!(hex(f.color2));
                args["headerColor"] = json!("#FFFFFF");
            }
            if f.stripes {
                args["stripeFill"] = json!("#EEEEEE");
            }
            actions.run("vector.table", args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_changes_are_read() {
        let c = parse_changes(
            "45.000 => 50.000
Ngày 01/11	Ngày 01/12

=> bỏ",
        );
        assert_eq!(c.len(), 2);
        assert_eq!(c[0]["find"], "45.000");
        assert_eq!(c[1]["put"], "Ngày 01/12");
    }

    #[test]
    fn excel_paste_and_merges_are_read() {
        let cells = parse_cells("Món\tGiá\nPhở\t45.000\n\n");
        assert_eq!(cells, vec![vec!["Món", "Giá"], vec!["Phở", "45.000"]]);
        assert_eq!(parse_cells("a; b;c")[0], vec!["a", "b", "c"]);
        assert_eq!(
            parse_merges("1,1,1,3; 2,2,2,1 ; x"),
            vec![[0, 0, 1, 3], [1, 1, 2, 1]]
        );
    }
}
