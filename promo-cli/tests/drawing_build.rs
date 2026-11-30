//! Drawing builds (core-private docs/DRAWING-BUILDS.md): a drawing whose
//! shapes arrive in steps. At rest a build IS the still drawing, pixel for
//! pixel through the renderer; partway it is not; a layer lasting its
//! content lasts the build, on the anchors that layer sets.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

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

fn shapes() -> Value {
    json!([
        {"id": "frame", "kind": "rect", "points": [[0, 0], [400, 225]], "strokeColorHex": "FFFFFF",
         "strokeWidth": 3, "cornerRadius": 20, "arrowStart": false, "arrowEnd": false},
        {"id": "box", "kind": "rect", "points": [[30, 40], [150, 180]], "strokeColorHex": "FF4040",
         "strokeWidth": 6, "fillColorHex": "30C060", "arrowStart": false, "arrowEnd": false},
        {"id": "dot", "kind": "oval", "points": [[200, 60], [300, 160]], "strokeColorHex": "FFD000",
         "strokeWidth": 5, "fillColorHex": "2050FF", "arrowStart": false, "arrowEnd": false},
        {"id": "arrow", "kind": "line", "points": [[160, 200], [380, 40]], "strokeColorHex": "00E0FF",
         "strokeWidth": 4, "arrowStart": false, "arrowEnd": true}
    ])
}

fn project(dir: &Path, name: &str, drawing: Value, layer: Value) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(path.join("Resources")).unwrap();
    let mut l = json!({"id": "L", "name": "l", "sortIndex": 0, "kind": "drawing", "isEnabled": true,
                       "startTime": 0, "duration": 6, "resourceID": "D", "keyframes": []});
    for (k, v) in layer.as_object().unwrap() {
        l[k] = v.clone();
    }
    let meta = json!({
        "id": "P", "name": name, "createdAt": 0, "state": "recorded", "trimStart": 0, "trimEnd": 0,
        "videoDuration": 0, "subtitles": [],
        "compositionSettings": {"canvasWidth": 640, "canvasHeight": 360, "backgroundColorHex": "101418"},
        "resources": [{"id": "D", "kind": "drawing", "filename": "", "displayName": "chart", "addedAt": 0,
                       "imageCuts": [], "disabledAudioTrackIndices": [], "drawing": drawing}],
        "layers": [l],
    });
    std::fs::write(path.join("metadata.json"), meta.to_string()).unwrap();
    path
}

fn build() -> Value {
    json!({
        "shapes": shapes(),
        "anchors": [{"name": "a", "at": 0.5}, {"name": "b", "after": 1.0}],
        "steps": [
            {"at": "a", "show": ["box"], "transition": {"kind": "wipe", "duration": 0.8}},
            {"at": "b", "show": ["dot", "arrow"], "transition": {"kind": "draw", "duration": 1.0}}
        ],
        "hold": 1.0
    })
}

fn pixels(project: &Path, time: f64, out: &Path) -> image::RgbaImage {
    promo(&[
        "still",
        project.to_str().unwrap(),
        "--time",
        &time.to_string(),
        "--out",
        out.to_str().unwrap(),
    ]);
    image::open(out).unwrap().to_rgba8()
}

#[test]
fn a_build_at_rest_is_the_still_drawing() {
    let dir = std::env::temp_dir().join(format!("promo-build-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let still = project(&dir, "Still.promo", json!({"shapes": shapes()}), json!({}));
    let built = project(&dir, "Build.promo", build(), json!({}));

    let a = pixels(&still, 5.0, &dir.join("still.png"));
    let b = pixels(&built, 5.0, &dir.join("rest.png"));
    assert!(
        a.as_raw() == b.as_raw(),
        "a build at rest draws the still drawing"
    );
    let mid = pixels(&built, 1.9, &dir.join("mid.png"));
    assert!(a.as_raw() != mid.as_raw(), "partway it is not");
    // Before the first step only the frame: the box's green is nowhere.
    let early = pixels(&built, 0.2, &dir.join("early.png"));
    let green = |img: &image::RgbaImage| {
        img.pixels()
            .filter(|p| p[1] > 150 && p[0] < 90 && p[2] < 130)
            .count()
    };
    assert!(green(&a) > 1000, "the box is green: {}", green(&a));
    assert_eq!(green(&early), 0, "nothing of the box before its step");

    let check = promo(&["validate", built.to_str().unwrap()]);
    assert!(check.starts_with("ok"), "{check}");
    let inspect = promo(&["inspect", built.to_str().unwrap()]);
    assert!(
        inspect.contains("step 2 at 1.50s (b)  + dot, arrow  draw 1.00s"),
        "{inspect}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_layer_lasts_its_build_on_its_own_anchors() {
    let dir = std::env::temp_dir().join(format!("promo-build-len-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fit = json!({"durationRule": {"kind": "fitContent"}});
    let plain = project(&dir, "Plain.promo", build(), fit.clone());
    let mut moved = fit;
    moved["anchors"] = json!({"a": 2.0});
    let moved = project(&dir, "Moved.promo", build(), moved);
    let explain = |p: &Path, time: f64| -> Value {
        let args = json!({"time": time, "layer": "L"}).to_string();
        let out: Value =
            serde_json::from_str(&promo(&["explain", p.to_str().unwrap(), "--args", &args]))
                .unwrap();
        out["layers"][0].clone()
    };
    let length = |p: &Path| {
        let life = &explain(p, 0.1)["life"];
        life["end"].as_f64().unwrap() - life["start"].as_f64().unwrap()
    };
    // b lands at 1.5, its draw ends at 2.5, plus the 1 s hold.
    assert!((length(&plain) - 3.5).abs() < 1e-6, "{}", length(&plain));
    // a set to 2: b (after 1) follows to 3, ends 4, holds to 5.
    assert!((length(&moved) - 5.0).abs() < 1e-6, "{}", length(&moved));
    let build = &explain(&moved, 1.0)["build"];
    assert_eq!(
        build["showing"],
        json!(["frame"]),
        "the box waits for a at 2: {build}"
    );
    assert!(build["step"].is_null());
    let check = promo(&["validate", moved.to_str().unwrap()]);
    assert!(check.starts_with("ok"), "{check}");
    // An anchor the drawing lacks is named.
    let stray = project(
        &dir,
        "Stray.promo",
        self::build(),
        json!({"anchors": {"zz": 1.0}}),
    );
    let check = promo(&["validate", stray.to_str().unwrap()]);
    assert!(check.contains("sets anchor \"zz\""), "{check}");
    let _ = std::fs::remove_dir_all(&dir);
}
