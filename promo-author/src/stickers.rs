//! Built-in stickers (issue #43): flat, hand-drawn-style props an
//! illustrated story reaches for — a sun, a magnifier, footprints, a
//! brain, a cassette — as SVGs, so an episode draws none of them in code.
//! Each is a vector resource once added (`promo sticker add`, or
//! `sticker` on promo_upsert_layer), its shapes separate elements, so the
//! SVG pop-in brings it in piece by piece. Colours are six named inks a
//! `name ink=2A1F1A accent=B0522F` spec swaps. Original art, Apache-2.0
//! with the rest of the repository.

use std::path::PathBuf;

/// Every sticker by name, its SVG.
pub const STICKERS: [(&str, &str); 37] = [
    ("arrow", include_str!("../stickers/arrow.svg")),
    ("bone", include_str!("../stickers/bone.svg")),
    ("book", include_str!("../stickers/book.svg")),
    ("brain", include_str!("../stickers/brain.svg")),
    ("bubble", include_str!("../stickers/bubble.svg")),
    ("camera", include_str!("../stickers/camera.svg")),
    ("check", include_str!("../stickers/check.svg")),
    ("clock", include_str!("../stickers/clock.svg")),
    ("cloud", include_str!("../stickers/cloud.svg")),
    ("cross", include_str!("../stickers/cross.svg")),
    ("drop", include_str!("../stickers/drop.svg")),
    ("exclaim", include_str!("../stickers/exclaim.svg")),
    ("flag", include_str!("../stickers/flag.svg")),
    ("flame", include_str!("../stickers/flame.svg")),
    ("footprint", include_str!("../stickers/footprint.svg")),
    ("footprints", include_str!("../stickers/footprints.svg")),
    ("gear", include_str!("../stickers/gear.svg")),
    ("globe", include_str!("../stickers/globe.svg")),
    ("heart", include_str!("../stickers/heart.svg")),
    ("leaf", include_str!("../stickers/leaf.svg")),
    ("lightbulb", include_str!("../stickers/lightbulb.svg")),
    ("magnifier", include_str!("../stickers/magnifier.svg")),
    ("moon", include_str!("../stickers/moon.svg")),
    ("mountain", include_str!("../stickers/mountain.svg")),
    ("note", include_str!("../stickers/note.svg")),
    ("pencil", include_str!("../stickers/pencil.svg")),
    ("planet", include_str!("../stickers/planet.svg")),
    ("question", include_str!("../stickers/question.svg")),
    ("rocket", include_str!("../stickers/rocket.svg")),
    ("sieve", include_str!("../stickers/sieve.svg")),
    ("sparkle", include_str!("../stickers/sparkle.svg")),
    ("star", include_str!("../stickers/star.svg")),
    ("sun", include_str!("../stickers/sun.svg")),
    ("tape", include_str!("../stickers/tape.svg")),
    ("telescope", include_str!("../stickers/telescope.svg")),
    ("tree", include_str!("../stickers/tree.svg")),
    ("truck", include_str!("../stickers/truck.svg")),
];

/// The colours a sticker is drawn in, by the name a spec swaps them by.
pub const INKS: [(&str, &str); 8] = [
    ("ink", "2A1F1A"),
    ("accent", "B0522F"),
    ("light", "F4E9D8"),
    ("warm", "E9A93A"),
    ("cool", "8FC1D8"),
    ("leaf", "7A9A54"),
    ("blush", "EDB4A8"),
    ("pale", "DCEFF7"),
];

/// The names, in order.
pub fn names() -> Vec<&'static str> {
    STICKERS.iter().map(|(n, _)| *n).collect()
}

/// `name [ink=RRGGBB …]` → the sticker's name and its SVG in those colours.
pub fn svg(spec: &str) -> Result<(String, String), String> {
    let mut words = spec.split_whitespace();
    let name = words
        .next()
        .ok_or("a sticker by name — `promo sticker list`")?;
    let (_, text) = STICKERS
        .iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| format!("no sticker \"{name}\" — {}", names().join(", ")))?;
    let mut text = text.to_string();
    for swap in words.flat_map(|w| w.split(',')).filter(|w| !w.is_empty()) {
        let (ink, hex) = swap
            .split_once('=')
            .ok_or_else(|| format!("`{swap}`: a colour is ink=RRGGBB"))?;
        let hex = hex.trim_start_matches('#').to_uppercase();
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("`{swap}`: {hex} is not RRGGBB"));
        }
        let (_, from) = INKS.iter().find(|(n, _)| *n == ink).ok_or_else(|| {
            format!(
                "`{swap}`: no ink \"{ink}\" — {}",
                INKS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
            )
        })?;
        text = text.replace(&format!("#{from}"), &format!("#{hex}"));
    }
    Ok((name.to_string(), text))
}

/// The sticker written to a fresh file of its own name, for an import to
/// copy in.
pub fn file(spec: &str) -> Result<PathBuf, String> {
    let (name, text) = svg(spec)?;
    let dir = std::env::temp_dir().join(format!(
        "promo-sticker-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{name}.svg"));
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// `promo sticker list`: the names, and the inks a spec swaps.
pub fn list() -> String {
    format!(
        "{} stickers: {}\ninks (name=RRGGBB to swap): {}",
        STICKERS.len(),
        names().join(", "),
        INKS.iter()
            .map(|(n, h)| format!("{n} {h}"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sticker_parses_and_recolours() {
        // Each parses as the renderer parses it, guards and all.
        let context = promo_svg::Context::for_resources(&std::env::temp_dir());
        for (name, text) in STICKERS {
            if let Err(why) = promo_svg::Picture::parse(text.as_bytes(), &context) {
                panic!("{name} does not parse: {why:?}");
            }
        }
        let (_, red) = svg("heart accent=FF0000").unwrap();
        assert!(red.contains("#FF0000") && !red.contains("#B0522F"));
        assert!(svg("unicorn").unwrap_err().contains("magnifier"));
        assert!(svg("heart glitter=FF0000").unwrap_err().contains("no ink"));
        assert!(svg("heart accent=red").unwrap_err().contains("RRGGBB"));
    }
}
