//! Built-in stickers (issue #43): `promo sticker add` imports one as a
//! vector resource in the inks asked for, and `sticker` on upsert-layer
//! makes the layer that shows it — read back from the rendered pixels.

use std::path::{Path, PathBuf};
use std::process::Command;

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

fn project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("promo-sticker-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Resources")).unwrap();
    std::fs::write(
        dir.join("metadata.json"),
        serde_json::json!({
            "id": "P", "name": "S", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 2, "videoDuration": 2, "subtitles": [],
            "compositionSettings": {"canvasWidth": 320, "canvasHeight": 180, "fps": 30,
                                    "backgroundColorHex": "FFFFFF"},
            "layers": [], "resources": []
        })
        .to_string(),
    )
    .unwrap();
    dir
}

fn green_pixels(dir: &Path) -> usize {
    let out = dir.join("f.png");
    promo(&[
        "still",
        dir.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--time",
        "1",
    ]);
    image::open(&out)
        .unwrap()
        .to_rgb8()
        .pixels()
        .filter(|p| p[1] > 200 && p[0] < 60 && p[2] < 60)
        .count()
}

#[test]
fn a_sticker_is_added_in_the_inks_asked_for() {
    let dir = project("heart");
    let said = promo(&[
        "sticker",
        "add",
        dir.to_str().unwrap(),
        "heart",
        "--id",
        "h",
        "--colors",
        "accent=00FF00",
    ]);
    assert!(said.contains("vector resource h"), "{said}");
    // A layer made from a sticker by name: its resource is imported too.
    promo(&[
        "upsert-layer",
        dir.to_str().unwrap(),
        "--args",
        r#"{"kind":"image","sticker":"star","id":"star","placement":{"height":20,"anchor":"topLeft"}}"#,
    ]);
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap()).unwrap();
    let resources = meta["resources"].as_array().unwrap();
    assert!(resources
        .iter()
        .any(|r| r["kind"] == "vector" && r["filename"] == "star.svg"));
    // Point the star layer at the green heart: the heart's accent is drawn.
    let mut meta = meta;
    for l in meta["layers"].as_array_mut().unwrap() {
        if l["id"] == "star" {
            l["resourceID"] = serde_json::json!("h");
            l["keyframes"][0]["placement"] = serde_json::json!({"height": 150});
        }
    }
    std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
    assert!(green_pixels(&dir) > 2000, "the heart is not drawn green");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unknown_sticker_names_the_set() {
    let dir = project("unknown");
    let run = Command::new(env!("CARGO_BIN_EXE_promo"))
        .args(["sticker", "add", dir.to_str().unwrap(), "unicorn"])
        .output()
        .unwrap();
    assert!(!run.status.success());
    assert!(String::from_utf8_lossy(&run.stderr).contains("magnifier"));
    let _ = std::fs::remove_dir_all(&dir);
}
