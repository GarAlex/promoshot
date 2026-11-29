//! Art-space placement (issue #28): an overlay `on` a scene layer, `at` a
//! point of its art, stays on that point as the scene's viewport pushes in
//! — before, through and after the ramp. Measured on the rendered frames
//! against the renderer's own drawing of the host: the host picture has a
//! black marker at the art point, and the overlay's red centre must sit on
//! the marker's centre in every frame.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const W: u32 = 480;
const H: u32 = 270;

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("promo-art-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Resources")).unwrap();
    dir
}

/// The scene: white, 960×540, a black 24 px block centred at (0.75, 0.70)
/// of the picture.
fn scene_png(dir: &Path) {
    let mut img = image::RgbImage::from_pixel(960, 540, image::Rgb([255, 255, 255]));
    let (cx, cy) = (720i64, 378i64);
    for y in cy - 12..cy + 12 {
        for x in cx - 12..cx + 12 {
            img.put_pixel(x as u32, y as u32, image::Rgb([0, 0, 0]));
        }
    }
    img.save(dir.join("Resources/scene.png")).unwrap();
    image::RgbImage::from_pixel(20, 20, image::Rgb([255, 0, 0]))
        .save(dir.join("Resources/dot.png"))
        .unwrap();
}

fn project(dir: &Path, overlay: Value, extra: Vec<Value>) {
    scene_png(dir);
    let mut resources = vec![
        json!({"id": "scene", "kind": "image", "filename": "scene.png", "displayName": "Scene",
               "addedAt": 0, "pixelWidth": 960, "pixelHeight": 540}),
        json!({"id": "dot", "kind": "image", "filename": "dot.png", "displayName": "Dot",
               "addedAt": 0, "pixelWidth": 20, "pixelHeight": 20}),
    ];
    resources.extend(extra);
    let file = json!({
        "id": "P", "name": "Art", "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 3, "videoDuration": 3, "subtitles": [],
        "compositionSettings": {"canvasWidth": W, "canvasHeight": H, "fps": 30,
                                "backgroundColorHex": "000000", "cornerRadius": 0,
                                "borderWidth": 0, "shadowOpacity": 0},
        "layers": [
            {"id": "art", "name": "Scene", "sortIndex": 0, "kind": "image", "isEnabled": true,
             "startTime": 0, "duration": 3, "resourceID": "scene",
             "keyframes": [
                {"id": "v0", "time": 0, "viewport": [0.0, 0.0, 1.0, 1.0]},
                {"id": "v1", "time": 2, "viewport": [0.5, 0.45, 0.45, 0.45], "easing": "easeInOut"}
             ]},
            overlay
        ],
        "resources": resources
    });
    std::fs::write(dir.join("metadata.json"), file.to_string()).unwrap();
}

fn still(dir: &Path, time: f64) -> image::RgbImage {
    let out = dir.join(format!("still-{time}.png"));
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args([
            "still",
            dir.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
        ])
        .args(["--time", &time.to_string()])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    image::open(&out).unwrap().to_rgb8()
}

/// The centre of the pixels `pick` takes.
fn centre(img: &image::RgbImage, pick: impl Fn(&image::Rgb<u8>) -> bool) -> Option<(f64, f64)> {
    let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
    for (x, y, p) in img.enumerate_pixels() {
        if pick(p) {
            sx += x as f64;
            sy += y as f64;
            n += 1.0;
        }
    }
    (n > 0.0).then(|| (sx / n, sy / n))
}

fn red(p: &image::Rgb<u8>) -> bool {
    p[0] > 180 && p[1] < 80 && p[2] < 80
}

fn black(p: &image::Rgb<u8>) -> bool {
    p[0] < 60 && p[1] < 60 && p[2] < 60
}

/// The overlay hides the middle of the marker, so the marker's centre is
/// read from a render without the overlay.
fn assert_stays_on_the_marker(dir: &Path, overlay: Value, extra: Vec<Value>) {
    assert_on_marker_at(dir, overlay, extra, &[0.0, 0.6, 1.0, 1.5, 2.0, 2.8]);
}

fn assert_on_marker_at(dir: &Path, overlay: Value, extra: Vec<Value>, times: &[f64]) {
    for &time in times {
        project(
            dir,
            json!({"id": "x", "name": "Off", "sortIndex": 1, "kind": "image",
                            "isEnabled": false, "startTime": 0, "duration": 3,
                            "resourceID": "dot", "keyframes": []}),
            extra.clone(),
        );
        let marker = centre(&still(dir, time), black).expect("the marker is drawn");
        project(dir, overlay.clone(), extra.clone());
        let dot = centre(&still(dir, time), red).expect("the overlay is drawn");
        let off = ((dot.0 - marker.0).powi(2) + (dot.1 - marker.1).powi(2)).sqrt();
        assert!(
            off <= 1.5,
            "at {time} s the overlay is at {dot:?}, the art point at {marker:?} ({off:.1} px off)"
        );
    }
}

#[test]
fn a_picture_on_the_art_stays_on_its_point_through_the_push() {
    let dir = folder("image");
    let overlay = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "image",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "dot",
        "keyframes": [{"id": "p", "time": 0,
                       "placement": {"height": 16, "on": "art", "at": [0.75, 0.70]}}]});
    assert_stays_on_the_marker(&dir, overlay, vec![]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_drawing_on_the_art_stays_on_its_point_through_the_push() {
    let dir = folder("drawing");
    let overlay = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "drawing",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "ring",
        "keyframes": [{"id": "p", "time": 0, "zoom": 0.08,
                       "placement": {"on": "art", "at": [0.75, 0.70]}}]});
    let ring = json!({"id": "ring", "kind": "drawing", "filename": "", "displayName": "Ring",
        "addedAt": 0,
        "drawing": {"shapes": [{"id": "r", "kind": "rect", "points": [[0, 0], [100, 100]],
                                "strokeColorHex": "FF0000", "strokeWidth": 0,
                                "fillColorHex": "FF0000",
                                "arrowStart": false, "arrowEnd": false}]}});
    assert_stays_on_the_marker(&dir, overlay, vec![ring]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_offset_nudges_in_canvas_pixels_and_canvas_space_is_unchanged() {
    let dir = folder("offset");
    // 30 px right of the art point, whatever the push does.
    let overlay = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "image",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "dot",
        "keyframes": [{"id": "p", "time": 0,
                       "placement": {"height": 16, "on": "art", "at": [0.75, 0.70],
                                     "offset": [30, 0]}}]});
    for time in [0.0, 2.0] {
        project(
            &dir,
            json!({"id": "x", "name": "Off", "sortIndex": 1, "kind": "image",
                             "isEnabled": false, "startTime": 0, "duration": 3,
                             "resourceID": "dot", "keyframes": []}),
            vec![],
        );
        let marker = centre(&still(&dir, time), black).unwrap();
        project(&dir, overlay.clone(), vec![]);
        let dot = centre(&still(&dir, time), red).unwrap();
        assert!(
            (dot.0 - marker.0 - 30.0).abs() <= 1.5,
            "{time}: {dot:?} vs {marker:?}"
        );
        assert!(
            (dot.1 - marker.1).abs() <= 1.5,
            "{time}: {dot:?} vs {marker:?}"
        );
    }
    // No `on`: the same placement in canvas space, where it always was.
    let canvas = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "image",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "dot",
        "keyframes": [{"id": "p", "time": 0,
                       "placement": {"height": 16, "anchor": "topLeft", "offset": [10, 10]}}]});
    project(&dir, canvas, vec![]);
    for time in [0.0, 2.0] {
        let dot = centre(&still(&dir, time), red).unwrap();
        assert!(
            (dot.0 - 17.5).abs() <= 1.0 && (dot.1 - 17.5).abs() <= 1.0,
            "{dot:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_particle_burst_on_the_art_is_born_on_its_point() {
    let dir = folder("particles");
    // A still burst — no speed, gravity, drag or spread — sits on its
    // emitter, so its red centre is where the emitter is drawn.
    let overlay = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "drawing",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "burst",
        "keyframes": [{"id": "p", "time": 0,
                       "placement": {"on": "art", "at": [0.75, 0.70]}}]});
    let burst = json!({"id": "burst", "kind": "particles", "filename": "", "displayName": "Burst",
        "addedAt": 0,
        "particles": {"anchor": [0.2, 0.3], "rate": 0, "burst": 12, "life": [10, 10],
                      "speed": [0, 0], "gravity": 0, "drag": 0, "spread": 0,
                      "size": [0.03, 0.03], "colors": ["FF0000"], "shape": "square"}});
    // Born at the layer's start, the burst is seen from the next frame on.
    assert_on_marker_at(&dir, overlay, vec![burst], &[0.1, 0.6, 1.0, 1.5, 2.0, 2.8]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validate_names_an_art_point_with_no_art() {
    let dir = folder("validate");
    let overlay = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "image",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "dot",
        "keyframes": [{"id": "p", "time": 0,
                       "placement": {"height": 16, "on": "nope", "at": [0.5, 0.5]}}]});
    project(&dir, overlay, vec![]);
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args(["validate", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(
        said.contains("`on` names \"nope\", which is no layer"),
        "{said}"
    );
    // A good one is not a fault.
    let good = json!({"id": "pin", "name": "Pin", "sortIndex": 1, "kind": "image",
        "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": "dot",
        "keyframes": [{"id": "p", "time": 0,
                       "placement": {"height": 16, "on": "art", "at": [0.5, 0.5]}}]});
    project(&dir, good, vec![]);
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args(["validate", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(!said.contains("canvas space"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}
