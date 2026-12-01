//! "Công thức": named sets of the Chỉnh chân dung sliders. A fresh install is
//! given a few to start from; the owner changes, adds and deletes them.

use serde::{Deserialize, Serialize};

use super::effects::PortraitSettings;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: PortraitSettings,
}

/// Bumped when `built_in` gains presets or changes those it has, so an
/// install that already took an earlier round is brought up once
/// ([`bring_up`]). Round 2: "Sống mũi cao" stands at 30, not at rest.
/// Round 3 (10/11, the owner): "Cân sáng" 80 and "Chi tiết mặt (AI)" 60
/// come down to 50. Round 4 (01/12, the owner): "Cân sáng" and "Xóa mụn" at
/// rest, "Đều màu da" 50.
pub const BUILT_IN_ROUND: u32 = 4;

/// Where round 3 of the built-in presets started "Cân sáng" and "Chi tiết
/// mặt (AI)" (10/11, the owner: 50 each).
const START_EXPOSURE: f32 = 50.0;
const START_AI_DETAIL: f32 = 50.0;

/// `settings` as an ID photo starts (01/12, the owner): "Cân sáng" and "Xóa
/// mụn" at rest, "Đều màu da" 50.
fn for_id_photo(settings: PortraitSettings) -> PortraitSettings {
    PortraitSettings {
        fix_exposure: 0.0,
        blemish: 0.0,
        even_tone: 50.0,
        ..settings
    }
}

/// The sliders an ID photo starts from when no preset has been chosen.
pub fn id_photo_start() -> PortraitSettings {
    for_id_photo(PortraitSettings::default())
}

/// The presets an install starts with. None changes the face's shape: they
/// are for ID photos.
pub fn built_in() -> Vec<Preset> {
    let mut presets = built_in_round_3();
    for preset in &mut presets {
        preset.settings = for_id_photo(preset.settings);
    }
    presets
}

/// The built-in presets as round 3 gave them, "Cân sáng", "Xóa mụn" and "Đều
/// màu da" each at a level of its own.
fn built_in_round_3() -> Vec<Preset> {
    let base = PortraitSettings {
        fix_exposure: START_EXPOSURE,
        ai_detail: START_AI_DETAIL,
        ..PortraitSettings::default()
    };
    let preset = |name: &str, settings: PortraitSettings| Preset {
        name: name.to_string(),
        settings,
    };
    vec![
        preset(
            "Ảnh thẻ nữ",
            PortraitSettings {
                smooth: 55.0,
                volume: 35.0,
                even_tone: 35.0,
                shine: 30.0,
                brighten: 10.0,
                blemish: 75.0,
                dark_circles: 45.0,
                eye_white: 30.0,
                iris: 20.0,
                teeth: 30.0,
                lip_saturation: 15.0,
                ..base
            },
        ),
        preset(
            "Ảnh thẻ nam",
            PortraitSettings {
                smooth: 25.0,
                volume: 40.0,
                even_tone: 20.0,
                shine: 30.0,
                dark_circles: 25.0,
                eye_white: 20.0,
                iris: 10.0,
                teeth: 20.0,
                sharpen: 30.0,
                look_strength: 60.0,
                ..base
            },
        ),
        preset(
            "Trẻ em",
            PortraitSettings {
                smooth: 10.0,
                volume: 10.0,
                ai_detail: 40.0,
                even_tone: 10.0,
                shine: 10.0,
                blemish: 30.0,
                dark_circles: 0.0,
                eye_white: 15.0,
                teeth: 0.0,
                sharpen: 15.0,
                look_strength: 60.0,
                ..base
            },
        ),
        preset(
            "Lớn tuổi",
            PortraitSettings {
                smooth: 50.0,
                volume: 45.0,
                even_tone: 35.0,
                brighten: 8.0,
                blemish: 70.0,
                dark_circles: 45.0,
                teeth: 30.0,
                ..base
            },
        ),
        preset(
            "Nhẹ, tự nhiên",
            PortraitSettings {
                smooth: 20.0,
                volume: 20.0,
                ai_detail: 40.0,
                even_tone: 15.0,
                shine: 15.0,
                blemish: 40.0,
                dark_circles: 15.0,
                eye_white: 10.0,
                iris: 10.0,
                teeth: 10.0,
                sharpen: 15.0,
                look_strength: 50.0,
                ..base
            },
        ),
    ]
}

/// Add the built-in presets whose names are not taken.
pub fn add_built_in(presets: &mut Vec<Preset>) {
    for preset in built_in() {
        if !presets.iter().any(|p| p.name == preset.name) {
            presets.push(preset);
        }
    }
}

/// The built-in presets as round 2 gave them: "Cân sáng" and "Chi tiết mặt
/// (AI)" at the defaults of the time.
fn built_in_round_2() -> Vec<Preset> {
    let mut presets = built_in_round_3();
    let d = PortraitSettings::default();
    for preset in &mut presets {
        preset.settings.fix_exposure = d.fix_exposure;
        if preset.settings.ai_detail == START_AI_DETAIL {
            preset.settings.ai_detail = d.ai_detail;
        }
    }
    presets
}

/// The built-in presets as round 1 gave them: "Sống mũi cao" at rest.
fn built_in_round_1() -> Vec<Preset> {
    let mut presets = built_in_round_2();
    for preset in &mut presets {
        preset.settings.nose_bridge = 0.0;
    }
    presets
}

/// Bring an install's presets from the round it `had` (0: none yet) up to
/// this one. A new install is given the built-in presets. One that has them
/// keeps what it deleted deleted and what the owner changed as changed; a
/// preset still exactly as an earlier round gave it becomes what it is now.
pub fn bring_up(presets: &[Preset], had: u32) -> Vec<Preset> {
    let mut presets = presets.to_vec();
    if had == 0 {
        add_built_in(&mut presets);
    } else if had < 2 {
        for (was, now) in built_in_round_1().into_iter().zip(built_in()) {
            let untouched = presets
                .iter_mut()
                .find(|kept| kept.name == was.name && kept.settings == was.settings);
            if let Some(kept) = untouched {
                kept.settings = now.settings;
            }
        }
    }
    if had != 0 && had < 3 {
        // The built-in presets kept from before stood at "Cân sáng" 80 and
        // "Chi tiết mặt (AI)" 60: those two come down to 50 (other values
        // the owner set stay).
        let names: Vec<String> = built_in().into_iter().map(|p| p.name).collect();
        for kept in presets.iter_mut().filter(|p| names.contains(&p.name)) {
            if kept.settings.fix_exposure >= 80.0 {
                kept.settings.fix_exposure = START_EXPOSURE;
            }
            if kept.settings.ai_detail >= 60.0 {
                kept.settings.ai_detail = START_AI_DETAIL;
            }
        }
    }
    if had != 0 && had < 4 {
        // "Cân sáng", "Xóa mụn" and "Đều màu da" still where a round left
        // them come to where an ID photo starts now; a value the owner set
        // stays.
        let d = PortraitSettings::default();
        for was in built_in_round_3() {
            let Some(kept) = presets.iter_mut().find(|p| p.name == was.name) else {
                continue;
            };
            let (now, s) = (for_id_photo(was.settings), &mut kept.settings);
            if s.fix_exposure == was.settings.fix_exposure || s.fix_exposure == d.fix_exposure {
                s.fix_exposure = now.fix_exposure;
            }
            if s.blemish == was.settings.blemish {
                s.blemish = now.blemish;
            }
            if s.even_tone == was.settings.even_tone {
                s.even_tone = now.even_tone;
            }
        }
    }
    presets
}

/// Keep `settings` under `name`, in place of the preset of that name.
pub fn keep(presets: &mut Vec<Preset>, name: &str, settings: PortraitSettings) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    match presets.iter_mut().find(|p| p.name == name) {
        Some(preset) => preset.settings = settings,
        None => presets.push(Preset {
            name: name.to_string(),
            settings,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::portrait::RetouchSettings;

    #[test]
    fn a_preset_is_kept_by_name_and_read_back() {
        let mut presets = Vec::new();
        let soft = PortraitSettings {
            smooth: 30.0,
            ..PortraitSettings::NEUTRAL
        };
        keep(&mut presets, "  Nữ ", soft);
        keep(&mut presets, "Nam", PortraitSettings::default());
        keep(&mut presets, "  ", soft);
        let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Nữ", "Nam"]);
        // The same name again replaces what it kept.
        let softer = PortraitSettings {
            smooth: 60.0,
            ..soft
        };
        keep(&mut presets, "Nữ", softer);
        assert_eq!((presets.len(), presets[0].settings), (2, softer));
        let json = serde_json::to_string(&presets).unwrap();
        assert_eq!(serde_json::from_str::<Vec<Preset>>(&json).unwrap(), presets);
        // A preset kept before a slider existed reads that slider's default.
        let old: Vec<Preset> =
            serde_json::from_str(r#"[{"name":"Cũ","settings":{"smooth":40.0}}]"#).unwrap();
        assert_eq!(old[0].settings.smooth, 40.0);
    }

    #[test]
    fn the_built_in_presets_are_distinct_and_leave_the_face_shape_alone() {
        let presets = built_in();
        assert!(presets.len() >= 3);
        let shape = |s: &PortraitSettings| {
            [
                s.face_slim,
                s.face_squeeze,
                s.chin_length,
                s.forehead_height,
                s.eye_size,
                s.eye_tilt,
                s.nose_slim,
                s.mouth_width,
                s.smile,
                s.lip_fullness,
                s.body_waist,
                s.body_shoulders,
                s.body_neck,
                s.body_arms,
                s.body_legs,
                s.body_leg_length,
            ]
        };
        for (i, a) in presets.iter().enumerate() {
            assert!(shape(&a.settings).iter().all(|&v| v == 0.0), "{}", a.name);
            // Each shows its own name in the dialog: none is the defaults or
            // another preset.
            assert_ne!(a.settings, PortraitSettings::default(), "{}", a.name);
            for b in &presets[i + 1..] {
                assert_ne!(a.name, b.name);
                assert_ne!(a.settings, b.settings, "{} / {}", a.name, b.name);
            }
        }
    }

    /// Opt-in visual probe: IAI_PORTRAIT_PRESET_PROBE is a folder of photos;
    /// each gets `preset_<name>.png`: as shot, then every built-in preset
    /// (without the AI detail), left to right.
    #[test]
    #[ignore]
    fn probe_built_in_presets() {
        use crate::core::portrait::{analyze, correct, looks, render};
        let Ok(dir) = std::env::var("IAI_PORTRAIT_PRESET_PROBE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.starts_with("preset_") || !(name.ends_with(".jpg") || name.ends_with(".png")) {
                continue;
            }
            let image = image::open(&path).unwrap().to_rgba8();
            let (w, h) = image.dimensions();
            let rgba = image.into_raw();
            let model = analyze(&rgba, w, h, false, None, &|_| {}).unwrap();
            let enabled = vec![true; model.faces.len()];
            let mut views = vec![rgba.clone()];
            for preset in built_in() {
                let settings = PortraitSettings {
                    ai_detail: 0.0,
                    ..preset.settings
                };
                let retouched = render(&rgba, &model, &settings, &enabled, &[]);
                let mut full = looks::with_retouch(&rgba, w, retouched);
                let fix = settings
                    .fixes()
                    .and_then(|fixes| correct::fix_lut(&model.light, &fixes));
                let look = settings
                    .studio_look()
                    .and_then(|(look, strength)| Some((looks::LookLut::new(look)?, strength)));
                let look = look.as_ref().map(|(lut, strength)| (lut, *strength));
                looks::grade(&mut full, w, fix.as_ref(), look, None);
                views.push(full);
            }
            let mut sheet = image::RgbaImage::new((w + 8) * views.len() as u32, h);
            for (k, view) in views.into_iter().enumerate() {
                let view = image::RgbaImage::from_raw(w, h, view).unwrap();
                image::imageops::replace(&mut sheet, &view, (k as u32 * (w + 8)) as i64, 0);
            }
            sheet.save(dir.join(format!("preset_{name}.png"))).unwrap();
        }
    }

    /// 10/11: the owner's presets kept from before stood at "Cân sáng" 80
    /// and "Chi tiết mặt (AI)" 60; round 3 brought both to 50 (round 4 then
    /// puts "Cân sáng" at rest) and left the rest, and the owner's own
    /// presets, alone.
    #[test]
    fn an_install_of_round_two_comes_all_the_way_up() {
        let old = |name: &str, ai_detail: f32| Preset {
            name: name.to_string(),
            settings: PortraitSettings {
                fix_exposure: 80.0,
                ai_detail,
                smooth: 55.0,
                ..PortraitSettings::default()
            },
        };
        let kept = vec![
            old("Ảnh thẻ nam", 60.0),
            old("Trẻ em", 40.0),
            old("Của tôi", 60.0),
        ];
        let now = bring_up(&kept, 2);
        let read = |i: usize| (now[i].settings.fix_exposure, now[i].settings.ai_detail);
        assert_eq!(read(0), (0.0, 50.0));
        assert_eq!(read(1), (0.0, 40.0));
        assert_eq!(read(2), (80.0, 60.0));
        assert_eq!(now[0].settings.smooth, 55.0);
        // Once there, nothing more moves.
        assert_eq!(bring_up(&now, BUILT_IN_ROUND), now);
        for preset in built_in() {
            assert!(preset.settings.ai_detail <= 50.0, "{}", preset.name);
        }
    }

    /// 01/12, the owner: an ID photo starts with "Cân sáng" 0, "Xóa mụn" 0
    /// and "Đều màu da" 50, whichever preset, or none, it starts from.
    #[test]
    fn an_id_photo_starts_at_the_owners_levels() {
        let read = |s: &PortraitSettings| (s.fix_exposure, s.blemish, s.even_tone);
        let wanted = (0.0, 0.0, 50.0);
        assert_eq!(read(&id_photo_start()), wanted);
        for preset in built_in() {
            assert_eq!(read(&preset.settings), wanted, "{}", preset.name);
        }
        // An install of round 3 is brought there...
        let mut kept = built_in_round_3();
        assert_eq!(bring_up(&kept, 3), built_in());
        // ...but for what its owner set, and the presets of their own.
        kept[0].settings.blemish = 33.0;
        kept.push(Preset {
            name: "Của tôi".to_string(),
            settings: PortraitSettings::default(),
        });
        let up = bring_up(&kept, 3);
        assert_eq!(read(&up[0].settings), (0.0, 33.0, 50.0));
        assert_eq!(up.last(), kept.last());
    }

    #[test]
    fn built_ins_are_added_beside_the_owners_presets_not_over_them() {
        let mine = PortraitSettings {
            smooth: 77.0,
            ..PortraitSettings::default()
        };
        let mut presets = vec![Preset {
            name: "Ảnh thẻ nữ".to_string(),
            settings: mine,
        }];
        add_built_in(&mut presets);
        assert_eq!(presets.len(), built_in().len());
        assert_eq!(presets[0].settings, mine);
        // Twice changes nothing.
        let once = presets.clone();
        add_built_in(&mut presets);
        assert_eq!(presets, once);
    }

    #[test]
    fn an_install_is_brought_up_without_undoing_what_its_owner_did() {
        // A new install is given every built-in preset as it is now.
        let fresh = bring_up(&[], 0);
        assert_eq!(fresh, built_in());
        assert!(fresh.iter().all(|p| p.settings.nose_bridge == 30.0));

        // An install of round 1: one preset as given, one the owner changed,
        // one they deleted, and one of their own.
        let given = built_in_round_1();
        assert!(given.iter().all(|p| p.settings.nose_bridge == 0.0));
        let changed = PortraitSettings {
            smooth: 77.0,
            ..given[1].settings
        };
        let mine = Preset {
            name: "Của tiệm".to_string(),
            settings: PortraitSettings::NEUTRAL,
        };
        let kept = vec![
            given[0].clone(),
            Preset {
                name: given[1].name.clone(),
                settings: changed,
            },
            mine.clone(),
        ];
        let up = bring_up(&kept, 1);
        assert_eq!(up.len(), 3, "what was deleted stays deleted");
        assert_eq!(up[0], built_in()[0], "as given: it is what it is now");
        assert_eq!(
            up[1].settings,
            for_id_photo(changed),
            "the owner's change stays, the three left alone come along"
        );
        assert_eq!(up[2], mine);
        // Brought up already, nothing more is done.
        assert_eq!(bring_up(&up, BUILT_IN_ROUND), up);
    }

    /// Opt-in: IAI_PRESETS_PROBE is a prefs.json; says what bringing its
    /// presets up from round 1 would change. Nothing is written.
    #[test]
    #[ignore]
    fn probe_bring_up() {
        let Ok(path) = std::env::var("IAI_PRESETS_PROBE") else {
            return;
        };
        let prefs: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let kept: Vec<Preset> = serde_json::from_value(prefs["portrait_presets"].clone()).unwrap();
        let up = bring_up(&kept, 1);
        for (was, now) in kept.iter().zip(&up) {
            println!(
                "{}: nose bridge {} -> {}{}",
                was.name,
                was.settings.nose_bridge,
                now.settings.nose_bridge,
                if was == now { " (kept as it is)" } else { "" }
            );
        }
    }
}
