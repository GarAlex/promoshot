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

/// The follow-ups from a real 12-scene episode: the title card over its own
/// picture at a side, inside the frame; one song file as the hook and the
/// song, two cuts; the song timed by its `sung` stamps; a voice speed; a
/// scene re-shot for the reel; a pop's sound, a shout, and a ducked bed.
#[test]
fn the_episode_follow_ups() {
    let dir = folder("follow");
    let scenes = spec(&dir);
    picture(&dir.join("img/s00.png"), 320, 180, [230, 230, 230]);
    take(&dir.join("boom.wav"), 0.5);
    take(&dir.join("bed.wav"), 3.0);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&scenes).unwrap()).unwrap();
    file["title"] = json!({"text": "Parade Balloons Over The Town", "sub": "Milo & Dot",
                           "img": "s00", "pos": "L", "tall": {"pos": "TC"}});
    file["hook"] = json!({"file": "song.wav", "trimStart": 0.0, "trimEnd": 1.5});
    file["song"]["sung"] =
        json!("[[A0]]\n[0.4:] Little bones in the sun\n[2.0:] Walking on and on");
    file["voiceSpeed"] = json!(1.25);
    file["bed"] = json!({"file": "bed.wav", "volume": 0.3});
    file["scenes"][0]["pops"][0]["sfx"] = json!("boom.wav");
    file["scenes"][1]["pops"] =
        json!([{"at": "upright", "kind": "shout", "text": "whoa", "pos": "TR"}]);
    file["scenes"][2]["tall"] = json!({"lines": [{"id": "l3t", "file": "tts/l3.wav",
                                                   "text": "Three million years of bones."}]});
    std::fs::write(&scenes, file.to_string()).unwrap();

    let wide = dir.join("Wide.promo");
    promo(&[
        "story",
        wide.to_str().unwrap(),
        "--scenes",
        scenes.to_str().unwrap(),
    ]);
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(wide.join("metadata.json")).unwrap())
            .unwrap();
    let layer = |id: &str| {
        meta["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no layer {id}"))
    };
    let resource = |id: &str| {
        meta["resources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no resource {id}"))
    };
    // One file, one resource, two cuts.
    let song = resource("song-take");
    assert_eq!(
        song["mediaCuts"].as_array().unwrap().len(),
        1,
        "the hook's cut"
    );
    assert_eq!(layer("hook")["resourceID"], "song-take");
    assert_eq!(layer("hook")["mediaCutID"], "song-take-hook");
    assert_eq!(
        layer("song")["duration"]["of"],
        "song",
        "named by the layer, not the file"
    );
    assert!(song["speech"]["sung"].as_str().unwrap().contains("[0.4:]"));
    // Speed, sfx, shout, the bed and its ducks.
    assert_eq!(resource("l1")["speed"], 1.25);
    assert_eq!(layer("sfx-1")["startTime"]["word"], "puzzle");
    let shout = meta["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["captionStyle"]["runs"][0]["text"] == "WHOA")
        .expect("the shout");
    assert!(shout["captionStyle"]["plate"].is_null());
    assert_eq!(layer("bed")["beyondEnd"], "loop");
    assert_eq!(layer("vo-l1")["duckDb"], -10.0);
    assert_eq!(layer("title-art")["resourceID"], "title-picture");
    assert_eq!(
        layer("title")["captionStyle"]["placement"]["anchor"],
        "left"
    );
    let check = promo(&["validate", wide.to_str().unwrap()]);
    assert!(check.starts_with("ok"), "{check}");
    // The hook hears the start of the file and the song the rest: no word
    // of it goes unheard.
    assert!(!check.contains("never heard"), "{check}");
    // The song is timed by its stamps (no transcriber needed for lines).
    let words = promo(&[
        "words",
        wide.to_str().unwrap(),
        "--resource",
        "song-take",
        "--json",
    ]);
    let words: Value = serde_json::from_str(&words).unwrap();
    assert!(
        words["source"] == "lines:lyria"
            || words["source"].as_str().unwrap().starts_with("transcribed"),
        "{}",
        words["source"]
    );
    // The title card, left, is inside the frame: no paper on the edges.
    let out = dir.join("title.png");
    promo(&[
        "still",
        wide.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--time",
        "0.9",
    ]);
    let img = image::open(&out).unwrap().to_rgb8();
    let (w, h) = img.dimensions();
    let paper = |x: u32, y: u32| {
        let p = img.get_pixel(x, y);
        p[0] > 235 && p[1] > 225 && p[2] > 200 && p[0] != p[2]
    };
    assert!(
        (0..h).all(|y| !paper(0, y) && !paper(1, y)),
        "the card touches the left edge"
    );
    assert!(
        (0..h).any(|y| (0..w / 2).any(|x| paper(x, y))),
        "no card on the left half"
    );

    // The tall cut: the re-shot scene's own line, the title at the top.
    let tall = dir.join("Tall.promo");
    promo(&[
        "story",
        tall.to_str().unwrap(),
        "--scenes",
        scenes.to_str().unwrap(),
        "--cut",
        "tall",
    ]);
    let meta: Value =
        serde_json::from_str(&std::fs::read_to_string(tall.join("metadata.json")).unwrap())
            .unwrap();
    let ids: Vec<&str> = meta["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"vo-l3t") && !ids.contains(&"vo-l3"),
        "{ids:?}"
    );
    let title = meta["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "title")
        .unwrap();
    assert_eq!(title["captionStyle"]["placement"]["anchor"], "top");
    let check = promo(&["validate", tall.to_str().unwrap()]);
    assert!(check.starts_with("ok"), "{check}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// One take played by two layers — a hook (a cut of its start) and the
/// whole song — hears all of its words: validate does not say the song's
/// later words are "never heard" because the hook, which plays first,
/// stops early.
#[test]
fn a_take_split_between_two_layers_is_all_heard() {
    let dir = folder("split");
    let project = dir.join("Split.promo");
    std::fs::create_dir_all(project.join("Resources")).unwrap();
    take(&project.join("Resources/song.wav"), 4.0);
    let file = json!({
        "id": "P", "name": "Split", "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 6, "videoDuration": 6, "subtitles": [],
        "compositionSettings": {"canvasWidth": 320, "canvasHeight": 180, "fps": 30},
        "layers": [
            {"id": "hook", "name": "Hook", "sortIndex": 0, "kind": "audio", "isEnabled": true,
             "startTime": 0, "duration": 1.0, "resourceID": "t", "mediaCutID": "t-hook", "keyframes": []},
            {"id": "song", "name": "Song", "sortIndex": 1, "kind": "audio", "isEnabled": true,
             "startTime": 1.5, "duration": {"sentence": 2, "of": "song", "offset": 0.3},
             "resourceID": "t", "keyframes": []}
        ],
        "resources": [{"id": "t", "kind": "audio", "filename": "song.wav", "displayName": "Song",
                       "addedAt": 0, "duration": 4.0, "transcript": "One two. Three four.", "speech": {"sung": "[0.2:] One two\n[2.2:] Three four"},
                       "mediaCuts": [{"id": "t-hook", "name": "hook", "trimStart": 0, "trimEnd": 1.0}]}]
    });
    std::fs::write(project.join("metadata.json"), file.to_string()).unwrap();
    // The take's own word times, handed over: one a second.
    let times = json!([{"text": "one", "start": 0.2, "end": 0.6}, {"text": "two", "start": 1.2, "end": 1.6},
                       {"text": "three", "start": 2.2, "end": 2.6}, {"text": "four", "start": 3.2, "end": 3.6}]);
    std::fs::write(dir.join("times.json"), times.to_string()).unwrap();
    promo(&[
        "words",
        project.to_str().unwrap(),
        "--resource",
        "t",
        "--import",
        dir.join("times.json").to_str().unwrap(),
    ]);
    let said = promo(&["validate", project.to_str().unwrap()]);
    assert!(!said.contains("never heard"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The post-steps after 0.8.1 (#41): the hook has karaoke too; a hook
/// and a line play out the part they play at their speed (a cut, a
/// voice speed) with no hand-set length; a reel whose hook is the first
/// chorus and whose song is the last keeps the hook's words its own.
#[test]
fn the_reel_hook_and_song_need_no_post_step() {
    let dir = folder("reel");
    let scenes = spec(&dir);
    take(&dir.join("song.wav"), 6.0);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&scenes).unwrap()).unwrap();
    file["hook"] = json!({"file": "song.wav", "trimStart": 0.0, "trimEnd": 1.5,
                          "lyric": "Little bones in the sun"});
    file["song"]["tall"] = json!({"trimStart": 4.0, "lines": ["Walking on and on"]});
    file["voiceSpeed"] = json!(1.25);
    std::fs::write(&scenes, file.to_string()).unwrap();

    let build = |name: &str, cut: &str| {
        let out = dir.join(name);
        promo(&[
            "story",
            out.to_str().unwrap(),
            "--scenes",
            scenes.to_str().unwrap(),
            "--cut",
            cut,
        ]);
        let check = promo(&["validate", out.to_str().unwrap()]);
        assert!(check.starts_with("ok"), "{cut}: {check}");
    };
    build("Wide.promo", "wide");
    build("Tall.promo", "tall");
    let meta = |name: &str| -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(dir.join(name).join("metadata.json")).unwrap(),
        )
        .unwrap()
    };
    let find = |v: &Value, list: &str, id: &str| -> Value {
        v[list]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("no {id} in {list}"))
    };

    // Wide: the hook is a stretch of the whole song: one take, karaoke on both.
    let w = meta("Wide.promo");
    assert_eq!(find(&w, "layers", "hook")["resourceID"], "song-take");
    assert!(
        find(&w, "layers", "hook")["captions"].is_object(),
        "the hook's karaoke"
    );

    // Tall: the last-chorus song says other words than the first-chorus
    // hook, so the hook is a take of its own with its lyric.
    let t = meta("Tall.promo");
    let hook = find(&t, "layers", "hook");
    assert_eq!(hook["resourceID"], "hook-take");
    assert!(hook["captions"].is_object());
    let hook_take = find(&t, "resources", "hook-take");
    let song_take = find(&t, "resources", "song-take");
    assert_eq!(hook_take["transcript"], "Little bones in the sun.");
    assert_eq!(song_take["transcript"], "Walking on and on.");
    assert_ne!(
        hook_take["filename"], song_take["filename"],
        "a take of its own"
    );
    // Only its stretch: the transcriber hears the hook, not the whole song,
    // and its bytes are not the song's, so the two takes' timings never mix.
    assert!(hook["mediaCutID"].is_null(), "the file is the stretch");
    let bytes = |r: &Value| {
        std::fs::read(
            dir.join("Tall.promo/Resources")
                .join(r["filename"].as_str().unwrap()),
        )
        .unwrap()
    };
    assert_ne!(bytes(&hook_take), bytes(&song_take));
    assert!(
        (hook_take["duration"].as_f64().unwrap() - 1.5).abs() < 0.01,
        "{}",
        hook_take["duration"]
    );

    // Lengths, resolved: the hook its cut, a line its take at 1.25.
    let resolved = |name: &str, id: &str| -> f64 {
        let args = json!({"time": 0.5, "layer": id}).to_string();
        let out = promo(&["explain", dir.join(name).to_str().unwrap(), "--args", &args]);
        let v: Value = serde_json::from_str(&out).unwrap();
        let life = &v["layers"][0]["life"];
        life["end"].as_f64().unwrap() - life["start"].as_f64().unwrap()
    };
    assert!(
        (resolved("Tall.promo", "hook") - 1.5).abs() < 0.01,
        "the cut, not the file"
    );
    assert!(
        (resolved("Wide.promo", "vo-l1") - 1.6).abs() < 0.01,
        "2 s at 1.25"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Issue #44: a hook's `fadeOut` is the tail after its phrase. The hook
/// fades over it, the first line comes in 0.6 s into it, the title card
/// comes down as the first scene comes up, and a field promo story does
/// not read is named in its answer rather than dropped in silence.
#[test]
fn the_hook_fades_under_the_first_line() {
    let dir = folder("fade");
    let scenes = spec(&dir);
    take(&dir.join("song.wav"), 6.0);
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&scenes).unwrap()).unwrap();
    file["hook"] = json!({"file": "song.wav", "trimStart": 0.0, "trimEnd": 3.0,
                          "fadeOut": 1.5, "fade": 2, "tall": {"fadeOut": 1.0}});
    std::fs::write(&scenes, file.to_string()).unwrap();

    let build = |name: &str, cut: &str| -> String {
        let out = dir.join(name);
        let said = promo(&[
            "story",
            out.to_str().unwrap(),
            "--scenes",
            scenes.to_str().unwrap(),
            "--cut",
            cut,
        ]);
        let check = promo(&["validate", out.to_str().unwrap()]);
        assert!(check.starts_with("ok"), "{cut}: {check}");
        said
    };
    let said = build("Wide.promo", "wide");
    assert!(said.contains("hook.fade"), "{said}");
    assert!(!said.contains("hook.fadeOut"), "{said}");
    build("Tall.promo", "tall");
    let life = |name: &str, id: &str| -> (f64, f64) {
        let args = json!({"time": 0.5, "layer": id}).to_string();
        let out = promo(&["explain", dir.join(name).to_str().unwrap(), "--args", &args]);
        let v: Value = serde_json::from_str(&out).unwrap();
        let life = &v["layers"][0]["life"];
        (
            life["start"].as_f64().unwrap(),
            life["end"].as_f64().unwrap(),
        )
    };
    let hook = |name: &str| {
        layers(&dir.join(name))
            .into_iter()
            .find(|l| l["id"] == "hook")
            .unwrap()
    };
    let near = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 0.01, "{what}: {a} vs {b}");

    // Wide: the hook is 3 s, fading over its last 1.5.
    assert_eq!(hook("Wide.promo")["fadeOut"], 1.5);
    near(life("Wide.promo", "hook").1, 3.0, "the hook's end");
    near(life("Wide.promo", "vo-l1").0, 2.1, "0.6 s into the fade");
    near(
        life("Wide.promo", "title").1,
        1.85,
        "the card, as scene 1 comes up",
    );
    near(
        life("Wide.promo", "scene-1").0,
        1.82,
        "scene 1 leads its line",
    );

    // Tall: its own fade, the same rule.
    assert_eq!(hook("Tall.promo")["fadeOut"], 1.0);
    near(
        life("Tall.promo", "vo-l1").0,
        2.6,
        "0.6 s into the shorter fade",
    );
    near(life("Tall.promo", "title").1, 2.35, "the card");
    let _ = std::fs::remove_dir_all(&dir);
}
