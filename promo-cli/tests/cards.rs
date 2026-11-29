//! Paper cards (issue #42), read from rendered frames: styled runs keep
//! their colours (with and without an outline), `fitWidth` shrinks the
//! type to the width and never grows it, a caption turns with its
//! `rotation`, the plates draw the same pixels every time, and validate
//! names a plate it does not draw.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("promo-cards-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Resources")).unwrap();
    dir
}

fn project(dir: &Path, style: Value, keyframes: Value) {
    let file = json!({
        "id": "P", "name": "Cards", "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 2, "videoDuration": 2, "subtitles": [],
        "compositionSettings": {"canvasWidth": 800, "canvasHeight": 450, "fps": 30,
                                "backgroundColorHex": "000000"},
        "layers": [
            {"id": "bg", "name": "bg", "sortIndex": 0, "kind": "background", "isEnabled": true,
             "startTime": 0, "duration": 2, "keyframes": [{"id": "g", "time": 0, "colorHex": "000000"}]},
            {"id": "card", "name": "Card", "sortIndex": 1, "kind": "caption", "isEnabled": true,
             "startTime": 0, "duration": 2, "captionStyle": style, "keyframes": keyframes}
        ],
        "resources": []
    });
    std::fs::write(dir.join("metadata.json"), file.to_string()).unwrap();
}

fn promo(args: &[&str]) -> (bool, String) {
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args(args)
        .output()
        .unwrap();
    (
        run.status.success(),
        String::from_utf8_lossy(&run.stdout).into_owned(),
    )
}

fn still(dir: &Path, name: &str) -> image::RgbImage {
    let out = dir.join(format!("{name}.png"));
    let (ok, _) = promo(&[
        "still",
        dir.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--time",
        "1",
    ]);
    assert!(ok);
    image::open(&out).unwrap().to_rgb8()
}

fn count(img: &image::RgbImage, pick: impl Fn(&image::Rgb<u8>) -> bool) -> usize {
    img.pixels().filter(|p| pick(p)).count()
}

/// The lit pixels' bounding box: (x0, y0, x1, y1).
fn bounds(img: &image::RgbImage) -> (u32, u32, u32, u32) {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0.iter().any(|c| *c > 30) {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    (x0, y0, x1, y1)
}

fn red(p: &image::Rgb<u8>) -> bool {
    p[0] > 190 && p[1] < 70 && p[2] < 70
}
fn blue(p: &image::Rgb<u8>) -> bool {
    p[2] > 190 && p[0] < 70 && p[1] < 90
}

#[test]
fn runs_keep_their_own_colours_with_and_without_an_outline() {
    let dir = folder("runs");
    let runs = json!([{"text": "RED WORDS", "colorHex": "FF0000"},
                      {"text": "BLUE WORDS", "colorHex": "0000FF", "fontSize": 30}]);
    for stroke in [0.0, 3.0] {
        project(
            &dir,
            json!({"fontSize": 48, "backgroundOpacity": 0, "strokeWidth": stroke,
                             "strokeColorHex": "FFFFFF", "runs": runs.clone(),
                             "placement": {"anchor": "center"}}),
            json!([]),
        );
        let img = still(&dir, &format!("runs-{stroke}"));
        assert!(count(&img, red) > 300, "stroke {stroke}: no red run");
        assert!(count(&img, blue) > 150, "stroke {stroke}: no blue run");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fit_width_shrinks_to_the_width_and_never_grows() {
    let dir = folder("fit");
    let text = "A HEADLINE FAR TOO LONG FOR THIS CARD";
    // Unfitted: the line wraps at the margins; fitted to 0.4 of 800 px,
    // the whole line fits in 320 px on one line.
    project(
        &dir,
        json!({"fontSize": 60, "backgroundColorHex": "FFFFFF", "backgroundOpacity": 1,
                         "padding": 10, "fitWidth": 0.4,
                         "placement": {"anchor": "center"}}),
        json!([]),
    );
    std::fs::write(dir.join("text.txt"), text).unwrap();
    let mut meta: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap()).unwrap();
    meta["layers"][1]["captionText"] = json!(text);
    std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
    let (x0, y0, x1, y1) = bounds(&still(&dir, "fit"));
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    assert!(
        (305..=322).contains(&w),
        "the card is {w} px wide, fitted to 320"
    );
    assert!(h < 60, "one line, shrunk: {h} px tall");
    // A short word is not blown up to the width.
    meta["layers"][1]["captionText"] = json!("HI");
    std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
    let (x0, _, x1, _) = bounds(&still(&dir, "short"));
    assert!(x1 - x0 < 140, "HI grew to {} px", x1 - x0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_caption_turns_with_its_rotation() {
    let dir = folder("turn");
    let style = json!({"fontSize": 40, "backgroundColorHex": "FFFFFF", "backgroundOpacity": 1,
                       "padding": 10, "placement": {"anchor": "center"}, "cornerRadius": 0});
    let meta_text = |rotation: f64| {
        project(
            &dir,
            style.clone(),
            json!([{"id": "k", "time": 0, "rotation": rotation}]),
        );
        let mut meta: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap())
                .unwrap();
        meta["layers"][1]["captionText"] = json!("A LONG FLAT CARD");
        std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
        let (x0, y0, x1, y1) = bounds(&still(&dir, &format!("turn-{rotation}")));
        ((x1 - x0 + 1) as f64, (y1 - y0 + 1) as f64)
    };
    let (w0, h0) = meta_text(0.0);
    let (_, h10) = meta_text(10.0);
    // A w0 × h0 box turned 10° is w0·sin10 + h0·cos10 tall.
    let expected = w0 * 10f64.to_radians().sin() + h0 * 10f64.to_radians().cos();
    assert!(
        (h10 - expected).abs() <= 4.0,
        "turned: {h10} px tall, a 10° turn makes {expected:.0}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plates_draw_the_same_pixels_every_time_and_validate_knows_them() {
    let dir = folder("plates");
    for plate in ["indexCard", "tag", "tape"] {
        project(
            &dir,
            json!({"fontSize": 40, "textColorHex": "2A1F1A", "plate": plate,
                             "placement": {"anchor": "center"},
                             "runs": [{"text": "PAPER"}, {"text": "card", "fontSize": 24}]}),
            json!([]),
        );
        let (ok, said) = promo(&["validate", dir.to_str().unwrap()]);
        assert!(ok && !said.contains("plate"), "{plate}: {said}");
        let a = still(&dir, &format!("{plate}-a"));
        let b = still(&dir, &format!("{plate}-b"));
        assert_eq!(
            a.as_raw(),
            b.as_raw(),
            "{plate} differs between two renders"
        );
        // Paper, not the default black panel: light pixels.
        let luma =
            |p: &image::Rgb<u8>| 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
        assert!(count(&a, |p| luma(p) > 140.0) > 2000, "{plate}: no paper");
    }
    project(
        &dir,
        json!({"fontSize": 40, "plate": "napkin", "runs": [{"text": "X"}]}),
        json!([]),
    );
    let (_, said) = promo(&["validate", dir.to_str().unwrap()]);
    assert!(said.contains("plate \"napkin\" is not one"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}
