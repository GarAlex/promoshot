//! `promo story` (issue #41): one data file, two cuts. Built from made
//! pictures and tone takes, the show is a valid project — lines chained,
//! each scene over its lines, a camera, pops and particles on words, the
//! song's stills over its lines — and the tall cut keeps the reel's scenes
//! and their tall pictures.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("promo-story-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("img")).unwrap();
    std::fs::create_dir_all(dir.join("img_v")).unwrap();
    std::fs::create_dir_all(dir.join("tts")).unwrap();
    dir
}

fn picture(path: &Path, w: u32, h: u32, colour: [u8; 3]) {
    image::RgbImage::from_pixel(w, h, image::Rgb(colour))
        .save(path)
        .unwrap();
}

/// `seconds` of a 220 Hz tone, 16-bit mono.
fn take(path: &Path, seconds: f64) {
    let rate = 16_000u32;
    let n = (seconds * rate as f64) as u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + n * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(n * 2).to_le_bytes());
    for i in 0..n {
        let v = ((i as f64 * 220.0 * std::f64::consts::TAU / rate as f64).sin() * 8000.0) as i16;
        wav.extend_from_slice(&v.to_le_bytes());
    }
    std::fs::write(path, wav).unwrap();
}

fn promo(args: &[&str]) -> String {
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8_lossy(&run.stdout).into_owned()
}

fn spec(dir: &Path) -> PathBuf {
    for n in 1..=3 {
        picture(
            &dir.join(format!("img/s0{n}.png")),
            320,
            180,
            [40 * n as u8, 90, 140],
        );
        picture(
            &dir.join(format!("img_v/s0{n}.png")),
            180,
            320,
            [200, 40 * n as u8, 60],
        );
        take(&dir.join(format!("tts/l{n}.wav")), 2.0);
    }
    take(&dir.join("song.wav"), 4.0);
    let scene = |n: u32, text: &str| {
        json!({
            "n": n, "img": format!("s0{n}"), "tall": {"img": format!("s0{n}")},
            "lines": [{"id": format!("l{n}"), "file": format!("tts/l{n}.wav"), "text": text}],
            "cam": [{"from": [0.5, 0.5, 1.0]}, {"at": "bones", "vp": [0.6, 0.4, 0.5], "ramp": 0.8}],
        })
    };
    let mut first = scene(1, "Here are the old bones of a puzzle.");
    first["pops"] = json!([{"at": "puzzle", "text": "NOVEMBER 24, 1974", "sub": "Hadar", "pos": "BL"},
                           {"at": "bones", "sticker": "bone", "pos": "TR"}]);
    first["fx"] = json!([{"at": "old", "recipe": "dust", "for": 1.5}]);
    let file = json!({
        "slug": "lucy",
        "title": {"text": "How Lucy walked", "sub": "Milo & Dot"},
        "scenes": [first, scene(2, "The bones say she walked upright."),
                   scene(3, "And her bones are three million years old.")],
        "reel": [1, 3],
        "song": {"file": "song.wav", "lines": ["Little bones in the sun", "Walking on and on"],
                 "stills": ["s02", "s03"]},
        "end": {"text": "Milo & Dot", "sub": "see you tomorrow"}
    });
    let path = dir.join("scenes.json");
    std::fs::write(&path, file.to_string()).unwrap();
    path
}

fn layers(project: &Path) -> Vec<Value> {
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(project.join("metadata.json")).unwrap())
            .unwrap();
    meta["layers"].as_array().unwrap().clone()
}

#[test]
fn one_data_file_makes_both_cuts() {
    let dir = folder("cuts");
    let scenes = spec(&dir);
    let wide = dir.join("Wide.promo");
    let said = promo(&[
        "story",
        wide.to_str().unwrap(),
        "--scenes",
        scenes.to_str().unwrap(),
    ]);
    assert!(said.contains("3 scene(s), 3 line(s), 2 pop(s)"), "{said}");
    let all = layers(&wide);
    let by = |id: &str| {
        all.iter()
            .find(|l| l["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    // Lines chained, each played out; a scene over its own lines.
    assert_eq!(by("vo-l2")["after"]["layer"], "vo-l1");
    assert_eq!(by("vo-l1")["durationRule"]["kind"], "fitContent");
    assert_eq!(by("scene-1")["during"]["layers"], json!(["vo-l1", "vo-l1"]));
    // The camera lands on its word, the move starting there.
    let cam = &by("scene-1")["keyframes"][1];
    assert_eq!(
        cam["time"],
        json!({"word": "bones", "of": "vo-l1", "offset": 0.8})
    );
    assert_eq!(cam["transitionDuration"], 0.8);
    // Pops and particles on words; the sticker is a vector resource.
    let pops: Vec<&Value> = all
        .iter()
        .filter(|l| l["id"].as_str().unwrap().starts_with("pop-"))
        .collect();
    assert_eq!(pops.len(), 2);
    assert!(pops.iter().any(|p| p["captionStyle"]["plate"] == "tag"));
    assert!(pops.iter().any(|p| p["kind"] == "image"));
    assert_eq!(by("fx-1-1")["startTime"]["word"], "old");
    // The song's stills split its lines; the end card is on its last line.
    assert_eq!(by("still-1")["during"]["words"], json!([1, 5]));
    assert_eq!(by("still-2")["during"]["words"], json!([6, 9]));
    assert_eq!(by("end")["during"]["sentence"], 2);
    let check = promo(&["validate", wide.to_str().unwrap()]);
    assert!(check.starts_with("ok"), "{check}");
    // The tall cut: the reel's scenes, tall pictures, a tall canvas.
    let tall = dir.join("Tall.promo");
    let said = promo(&[
        "story",
        tall.to_str().unwrap(),
        "--scenes",
        scenes.to_str().unwrap(),
        "--cut",
        "tall",
    ]);
    assert!(
        said.contains("1080×1920") && said.contains("2 scene(s)"),
        "{said}"
    );
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(tall.join("metadata.json")).unwrap())
            .unwrap();
    assert_eq!(meta["compositionSettings"]["canvasHeight"], 1920.0);
    let ids: Vec<&str> = meta["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"scene-3") && !ids.contains(&"scene-2"),
        "{ids:?}"
    );
    let picture = meta["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "img-1")
        .unwrap();
    assert_eq!(picture["pixelHeight"], 320.0, "the tall picture");
    let check = promo(&["validate", tall.to_str().unwrap()]);
    assert!(check.starts_with("ok"), "{check}");
    // And it draws.
    let out = dir.join("f.png");
    promo(&[
        "still",
        wide.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--time",
        "4",
    ]);
    let lit = image::open(&out)
        .unwrap()
        .to_rgb8()
        .pixels()
        .filter(|p| p.0.iter().any(|c| *c > 60))
        .count();
    assert!(lit > 100_000, "a scene is drawn at 4 s");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_word_no_line_says_is_named() {
    let dir = folder("missing");
    let scenes = spec(&dir);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&scenes).unwrap()).unwrap();
    file["scenes"][0]["pops"][0]["at"] = json!("dinosaur");
    std::fs::write(&scenes, file.to_string()).unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args([
            "story",
            dir.join("X.promo").to_str().unwrap(),
            "--scenes",
            scenes.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("no line says \"dinosaur\""));
    let _ = std::fs::remove_dir_all(&dir);
}
