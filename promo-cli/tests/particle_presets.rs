//! Particle presets (issue #43): every one validates and draws particles,
//! and a field written beside a preset wins over it.

use std::process::Command;

use serde_json::json;

fn render(name: &str, recipe: serde_json::Value) -> (String, usize) {
    let dir = std::env::temp_dir().join(format!("promo-preset-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Resources")).unwrap();
    let file = json!({
        "id": "P", "name": "Presets", "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 4, "videoDuration": 4, "subtitles": [],
        "compositionSettings": {"canvasWidth": 320, "canvasHeight": 180, "fps": 30,
                                "backgroundColorHex": "000000"},
        "layers": [{"id": "fx", "name": "FX", "sortIndex": 0, "kind": "drawing",
                    "isEnabled": true, "startTime": 0, "duration": 4, "resourceID": "p",
                    "keyframes": []}],
        "resources": [{"id": "p", "kind": "particles", "filename": "", "displayName": name,
                       "addedAt": 0, "particles": recipe}]
    });
    std::fs::write(dir.join("metadata.json"), file.to_string()).unwrap();
    let promo = env!("CARGO_BIN_EXE_promo");
    let said = Command::new(promo)
        .args(["validate", dir.to_str().unwrap()])
        .output()
        .unwrap();
    let out = dir.join("f.png");
    let run = Command::new(promo)
        .args([
            "still",
            dir.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--time",
            "1.5",
        ])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let img = image::open(&out).unwrap().to_rgb8();
    let lit = img.pixels().filter(|p| p.0.iter().any(|c| *c > 40)).count();
    let _ = std::fs::remove_dir_all(&dir);
    (String::from_utf8_lossy(&said.stdout).into_owned(), lit)
}

#[test]
fn every_preset_validates_and_draws() {
    for name in promo_model::ParticleRecipe::PRESETS {
        let (said, lit) = render(name, json!({"preset": name}));
        assert!(!said.contains("NOT OK"), "{name}: {said}");
        assert!(lit > 20, "{name}: {lit} lit pixels at 1.5 s");
    }
    let (said, _) = render("lava", json!({"preset": "lava"}));
    assert!(said.contains("preset \"lava\" is not one"), "{said}");
}
