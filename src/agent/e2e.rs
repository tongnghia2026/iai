//! An agent's whole errand, through MCP as a client sends it: photos in a
//! folder → print sheets → a PDF, checked by numbers (`analyze.region`),
//! never by looking. The heavy one makes real ID photos first.

use std::path::{Path, PathBuf};

use iai_automation::mcp::Server;
use iai_automation::{Gate, LocalHost, Roots};
use iai_engine::{Engine, Policy, Source};
use serde_json::{Value, json};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("iai-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn host() -> LocalHost {
    LocalHost::new(Engine::new(
        crate::app::engine::command_registry(),
        Source::Agent,
        Policy::agent(),
    ))
}

fn call_tool(server: &mut Server<'_>, name: &str, arguments: Value) -> Value {
    let msg = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}
    });
    server.handle_text(&msg.to_string()).expect("an answer")["result"].clone()
}

/// Run `command` as an agent does (`iai_command_run`, then
/// `iai_job_status` while a long one still runs); its result, or the error
/// when `ok` is false.
fn run(server: &mut Server<'_>, command: &str, args: Value, ok: bool) -> Value {
    let mut r = call_tool(
        server,
        "iai_command_run",
        json!({"command": command, "args": args}),
    );
    for _ in 0..20 {
        let running = &r["structuredContent"];
        if r["isError"] == json!(true) || running.get("job").is_none() {
            break;
        }
        let job = running["job"].clone();
        r = call_tool(
            server,
            "iai_job_status",
            json!({"job": job, "waitSeconds": 120}),
        );
    }
    assert_eq!(r["isError"], json!(!ok), "{command}: {r}");
    if ok {
        r["structuredContent"]["result"].clone()
    } else {
        r["structuredContent"]["error"].clone()
    }
}

/// The prints on a sheet: the raster layers inside its groups.
fn prints(server: &mut Server<'_>, doc: &Value) -> Vec<Value> {
    let info = run(server, "doc.inspect", json!({"doc": doc}), true);
    info["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["kind"] == "raster" && !l["parent"].is_null())
        .cloned()
        .collect()
}

/// The mean colour of `layer`'s area, `inset` pixels in from its edges.
fn mean_inside(server: &mut Server<'_>, doc: &Value, layer: &Value, inset: i64) -> String {
    let b = &layer["bounds"];
    let (x, y) = (b["x"].as_i64().unwrap(), b["y"].as_i64().unwrap());
    let (w, h) = (b["w"].as_i64().unwrap(), b["h"].as_i64().unwrap());
    let rect = json!({"x": x + inset, "y": y + inset, "w": w - 2 * inset, "h": h - 2 * inset});
    let measured = run(
        server,
        "analyze.region",
        json!({"doc": doc, "rect": rect}),
        true,
    );
    measured["mean"].as_str().unwrap().to_string()
}

fn write_photo(path: &Path, rgb: [u8; 3]) {
    image::RgbImage::from_pixel(900, 1200, image::Rgb(rgb))
        .save(path)
        .unwrap();
}

#[test]
fn an_agent_lays_out_a_folder_of_photos_and_writes_the_pdf() {
    let (photos, out) = (Dir::new("photos"), Dir::new("out"));
    for (name, rgb) in [
        ("1.png", [255, 0, 0]),
        ("2.png", [0, 255, 0]),
        ("10.png", [0, 0, 255]),
    ] {
        write_photo(&photos.0.join(name), rgb);
    }
    let roots = Roots::new(&[photos.0.clone()], &[out.0.clone()]).unwrap();
    let mut host = host();
    let mut server = Server::new(&mut host, Gate::new(Policy::agent(), roots), "test").unwrap();

    let sheet_spec = json!({"kind": "grid", "paper": "10x15", "photo": "3x4"});
    let imposed = run(
        &mut server,
        "print.impose_sheet",
        json!({"source": {"kind": "folder", "path": photos.0.display().to_string()},
               "sheet": sheet_spec, "copies": 2}),
        true,
    );
    assert_eq!(imposed["copiesPlaced"], json!(6), "{imposed}");
    let sheet = imposed["sheets"][0]["doc"].clone();

    // Two prints of each photo, in the order of the names, each its colour.
    let placed = prints(&mut server, &sheet);
    assert_eq!(placed.len(), 6);
    let mut means: Vec<String> = placed
        .iter()
        .map(|p| mean_inside(&mut server, &sheet, p, 12))
        .collect();
    means.sort();
    assert_eq!(
        means,
        [
            "#0000FF", "#0000FF", "#00FF00", "#00FF00", "#FF0000", "#FF0000"
        ]
    );

    let pdf = run(
        &mut server,
        "export.pdf",
        json!({"doc": sheet, "path": "to_in.pdf"}),
        true,
    );
    assert_eq!(pdf["pages"], json!(1));
    let bytes = std::fs::read(out.0.join("to_in.pdf")).unwrap();
    assert!(bytes.starts_with(b"%PDF") && bytes.len() > 10_000);

    // A folder never granted is not read.
    let elsewhere = Dir::new("elsewhere");
    write_photo(&elsewhere.0.join("x.png"), [9, 9, 9]);
    let e = run(
        &mut server,
        "print.impose_sheet",
        json!({"source": {"kind": "folder", "path": elsewhere.0.display().to_string()},
               "sheet": {"kind": "grid", "paper": "10x15", "photo": "3x4"}}),
        false,
    );
    assert_eq!(e["code"], "permission_denied");
}

/// Opt-in and slow (the face and cut-out models): IAI_AGENT_E2E_PHOTOS is
/// a folder of portraits (twenty, say). Each becomes a 3×4 ID photo on
/// blue, the ID photos are laid out on 10×15 sheets, the sheets go to one
/// PDF per sheet, and every print's top corners must be the blue.
#[test]
#[ignore]
fn probe_agent_makes_id_photos_of_a_folder_and_prints_them() {
    let Ok(source) = std::env::var("IAI_AGENT_E2E_PHOTOS") else {
        return;
    };
    crate::core::ai::take_model_test_turn();
    let source = PathBuf::from(source);
    let mut portraits: Vec<PathBuf> = std::fs::read_dir(&source)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png"))
        })
        .collect();
    portraits.sort();
    let out = Dir::new("id-photos");
    let made = out.0.join("the");
    std::fs::create_dir_all(&made).unwrap();
    let roots = Roots::new(&[source.clone()], &[out.0.clone()]).unwrap();
    let mut host = host();
    let mut server = Server::new(&mut host, Gate::new(Policy::agent(), roots), "test").unwrap();
    let started = std::time::Instant::now();

    for (i, photo) in portraits.iter().enumerate() {
        let opened = run(
            &mut server,
            "file.open",
            json!({"path": photo.display().to_string()}),
            true,
        );
        let doc = opened["doc"].clone();
        let made_one = run(
            &mut server,
            "id_photo.make",
            json!({"doc": doc, "size": "3x4", "backdrop": "blue"}),
            true,
        );
        eprintln!("{}: {}", photo.display(), made_one["message"]);
        run(
            &mut server,
            "file.export",
            json!({"doc": doc, "path": format!("the/{:02}.png", i + 1)}),
            true,
        );
    }
    let imposed = run(
        &mut server,
        "print.impose_sheet",
        json!({"source": {"kind": "folder", "path": made.display().to_string()},
               "sheet": {"kind": "grid", "paper": "10x15", "photo": "3x4"}, "copies": 2}),
        true,
    );
    assert_eq!(
        imposed["copiesPlaced"].as_u64().unwrap() as usize,
        portraits.len() * 2,
        "{imposed}"
    );
    for (n, sheet) in imposed["sheets"].as_array().unwrap().iter().enumerate() {
        let doc = sheet["doc"].clone();
        for print in prints(&mut server, &doc) {
            // The photo's two top corners: the backdrop. A print laid
            // sideways is turned a quarter clockwise, its top to the right.
            let b = &print["bounds"];
            let (x, y) = (b["x"].as_i64().unwrap(), b["y"].as_i64().unwrap());
            let (w, h) = (b["w"].as_i64().unwrap(), b["h"].as_i64().unwrap());
            let (inset, side) = (8, 40);
            let (left, right) = (x + inset, x + w - inset - side);
            let (top, bottom) = (y + inset, y + h - inset - side);
            let corners = if w > h {
                [(right, top), (right, bottom)]
            } else {
                [(left, top), (right, top)]
            };
            for (cx, cy) in corners {
                let rect = json!({"x": cx, "y": cy, "w": side, "h": side});
                let corner = run(
                    &mut server,
                    "analyze.region",
                    json!({"doc": doc, "rect": rect}),
                    true,
                );
                assert_eq!(corner["mean"], "#0090FF", "{}: {corner}", print["name"]);
            }
        }
        run(
            &mut server,
            "export.pdf",
            json!({"doc": doc, "path": format!("to_in_{}.pdf", n + 1)}),
            true,
        );
    }
    eprintln!(
        "{} portraits → {} sheets in {:?}",
        portraits.len(),
        imposed["sheets"].as_array().unwrap().len(),
        started.elapsed()
    );
    // Kept for a look when asked.
    if let Ok(keep) = std::env::var("IAI_AGENT_E2E_KEEP") {
        std::fs::create_dir_all(&keep).unwrap();
        for entry in std::fs::read_dir(&out.0).unwrap().flatten() {
            if entry.path().extension().is_some_and(|e| e == "pdf") {
                std::fs::copy(entry.path(), Path::new(&keep).join(entry.file_name())).unwrap();
            }
        }
    }
}
