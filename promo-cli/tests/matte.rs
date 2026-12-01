//! A video MATTE through the built binary: `maskResourceID` naming a
//! black-and-white clip keeps the layer where the clip is white. The clips
//! are real H.264 files in limited range, decoded by the same path every
//! render reads — so a black that came back as 16/255 grey would leave a
//! faint layer where the ground should be, and this would see it.
//!
//! The matte changes half-way: white on the LEFT for its first two
//! seconds, on the RIGHT for the last two. Each probe asks which half of a
//! red layer survives over a green ground, so timing (layer start, trim),
//! the content's crop (a viewport) and the invert flag each show as a
//! different half.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

const GROUND: [u8; 3] = [0, 255, 0];
const RED: [u8; 3] = [255, 0, 0];

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("promo-matte-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Resources")).unwrap();
    dir
}

fn ffmpeg(args: &[&str]) {
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .status()
        .expect("ffmpeg");
    assert!(made.success(), "ffmpeg {args:?}");
}

/// The content (solid red, 4 s) and the matte (left half white for 2 s,
/// then the right half), both 64x36 at 30 fps in yuv420p — limited range,
/// as every camera and encoder writes it. The matte is HALF the content's
/// size: only its shape and timing have to match.
fn clips(dir: &Path) {
    let res = dir.join("Resources");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=red:s=128x72:d=4:r=30",
        "-pix_fmt",
        "yuv420p",
        res.join("content.mp4").to_str().unwrap(),
    ]);
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "color=black:s=64x36:d=2:r=30,drawbox=x=0:y=0:w=32:h=36:color=white:t=fill",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=64x36:d=2:r=30,drawbox=x=32:y=0:w=32:h=36:color=white:t=fill",
        "-filter_complex",
        "[0:v][1:v]concat=n=2:v=1[v]",
        "-map",
        "[v]",
        "-pix_fmt",
        "yuv420p",
        res.join("matte.mp4").to_str().unwrap(),
    ]);
}

fn write(dir: &Path, layer: Value, content_trim: (f64, f64)) {
    let file = json!({
        "id": "P", "name": "Matte", "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 4, "videoDuration": 4, "subtitles": [],
        "compositionSettings": {"canvasWidth": 320, "canvasHeight": 180, "fps": 30,
                                "backgroundColorHex": "00FF00"},
        "layers": [
            {"id": "bg", "name": "Ground", "sortIndex": 0, "kind": "background",
             "isEnabled": true, "startTime": 0, "duration": 6,
             "keyframes": [{"id": "g", "time": 0, "colorHex": "00FF00"}]},
            layer
        ],
        "resources": [
            {"id": "content", "kind": "video", "filename": "content.mp4",
             "displayName": "Content", "addedAt": 0, "duration": 4,
             "trimStart": content_trim.0, "trimEnd": content_trim.1,
             "videoNaturalWidth": 128, "videoNaturalHeight": 72},
            {"id": "matte", "kind": "video", "filename": "matte.mp4",
             "displayName": "Matte", "addedAt": 0, "duration": 4,
             "trimStart": 0, "trimEnd": 4,
             "videoNaturalWidth": 64, "videoNaturalHeight": 36}
        ]
    });
    std::fs::write(dir.join("metadata.json"), file.to_string()).unwrap();
}

/// The red layer over the whole canvas, matted.
fn layer(extra: Value) -> Value {
    let mut layer = json!({
        "id": "clip", "name": "Clip", "sortIndex": 1, "kind": "video",
        "isEnabled": true, "startTime": 0, "duration": 4, "resourceID": "content",
        "maskResourceID": "matte",
        "keyframes": [{"id": "p", "time": 0, "placement": {"mode": "fill"}}]
    });
    for (key, value) in extra.as_object().unwrap() {
        layer[key] = value.clone();
    }
    layer
}

/// The pixel at the middle of the left and of the right half at `time`.
fn halves(dir: &Path, time: f64) -> ([u8; 3], [u8; 3]) {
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
        .expect("promo");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let picture = image::open(&out).expect("a still").to_rgb8();
    let (w, h) = picture.dimensions();
    let at = |x: u32| picture.get_pixel(x, h / 2).0;
    (at(w / 4), at(w * 3 / 4))
}

fn close(got: [u8; 3], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 6)
}

#[track_caller]
fn assert_halves(dir: &Path, time: f64, left: [u8; 3], right: [u8; 3], why: &str) {
    let (l, r) = halves(dir, time);
    assert!(
        close(l, left) && close(r, right),
        "{why} at {time}s: left {l:?} right {r:?}, wanted {left:?} / {right:?}"
    );
}

#[test]
fn a_video_matte_keeps_the_content_where_it_is_white() {
    let dir = folder("plain");
    clips(&dir);
    write(&dir, layer(json!({})), (0.0, 4.0));
    // Black is CLEAR — the ground shows pure, not through a 16/255 veil.
    assert_halves(&dir, 1.0, RED, GROUND, "white left");
    // The matte plays: its second half is white on the right.
    assert_halves(&dir, 3.0, GROUND, RED, "white right");

    // Inverted: the white becomes the hole.
    write(&dir, layer(json!({"maskInverted": true})), (0.0, 4.0));
    assert_halves(&dir, 1.0, GROUND, RED, "inverted");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The matte is read at the CONTENT's source time: a layer starting late
/// and a trimmed resource both move which half the matte shows.
#[test]
fn a_matte_follows_the_contents_clock() {
    let dir = folder("clock");
    clips(&dir);
    // Starting at 1 s: canvas 2.5 s is source 1.5 s, the left half.
    write(&dir, layer(json!({"startTime": 1.0})), (0.0, 4.0));
    assert_halves(&dir, 2.5, RED, GROUND, "a late start");
    // Trimmed to 2…4 s: canvas 0.5 s is source 2.5 s, the right half.
    write(&dir, layer(json!({"duration": 2.0})), (2.0, 4.0));
    assert_halves(&dir, 0.5, GROUND, RED, "a trim");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The matte is read over the content's own FRAME: a viewport showing
/// only the content's left half shows only the matte's left half, so at
/// 1 s (white left) the whole layer stays and at 3 s it all clears.
#[test]
fn a_matte_rides_the_contents_crop() {
    let dir = folder("crop");
    clips(&dir);
    let cropped = json!({"keyframes": [{"id": "p", "time": 0,
                                        "placement": {"mode": "fill"},
                                        "viewport": [0.0, 0.0, 0.5, 1.0]}]});
    write(&dir, layer(cropped), (0.0, 4.0));
    assert_halves(&dir, 1.0, RED, RED, "the left half, cropped");
    assert_halves(&dir, 3.0, GROUND, GROUND, "the left half, now black");
    let _ = std::fs::remove_dir_all(&dir);
}
