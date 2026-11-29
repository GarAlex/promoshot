//! The second opinion (issue #36): a take the aligner is unsure of is
//! heard by the listener the host passes, once — a surer record is stored
//! in the alignment's place; one that heard no better marks the alignment
//! so the next open does not ask again.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use promo_media::words::{timing_with, AlignOptions};
use promo_model::speech::{SpokenWord, TakeTiming, TimingSource};
use promo_model::word_cache::Take;

const SCRIPT: &str = "Salt on the window and rails humming low";

/// A project folder holding one take of noise — nothing the aligner can
/// follow, so its alignment is unsure.
fn project(name: &str) -> (PathBuf, Take) {
    let dir = std::env::temp_dir().join(format!("promo-listen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Resources")).unwrap();
    let file = dir.join("Resources/take.wav");
    let rate = 16_000u32;
    let mut seed = 7u32;
    let samples: Vec<i16> = (0..rate * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 16) as i16) / 6
        })
        .collect();
    let mut wav = Vec::new();
    let data = (samples.len() * 2) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(&file, wav).unwrap();
    let take = Take {
        id: "song".into(),
        file,
        script: SCRIPT.into(),
        lines: Vec::new(),
    };
    (dir, take)
}

/// What a transcriber would answer: every word heard, evenly.
fn heard(take: &Take) -> TakeTiming {
    let words: Vec<SpokenWord> = SCRIPT
        .split_whitespace()
        .enumerate()
        .map(|(i, w)| SpokenWord {
            text: w.into(),
            start: 0.2 + i as f64 * 0.3,
            end: Some(0.45 + i as f64 * 0.3),
            chars: None,
        })
        .collect();
    let spoken = promo_speech::timing::Spoken {
        words,
        source: TimingSource::Transcribed("local".into()),
        confidence: 0.9,
        against: take.script.clone(),
    };
    promo_speech::timing::record(&take.script, &spoken, 3.0)
}

fn cleanup(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unsure_take_is_heard_once_and_the_record_stands() {
    let (dir, take) = project("surer");
    let asked = Cell::new(0);
    let listen = |t: &Take| {
        asked.set(asked.get() + 1);
        Ok(heard(t))
    };
    let options = AlignOptions::default();
    let first = timing_with(&dir, &take, &options, false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 1);
    assert!(first.transcribed);
    assert_eq!(
        first.timing.source,
        TimingSource::Transcribed("local".into())
    );
    assert!((first.timing.words[1].start - 0.5).abs() < 1e-6);
    // Stored: the next open reads it and asks nobody.
    let again = timing_with(&dir, &take, &options, false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 1);
    assert!(again.from_cache && !again.transcribed);
    assert_eq!(
        again.timing.source,
        TimingSource::Transcribed("local".into())
    );
    // Without a listener it is the same record: transcriptions are
    // authoritative.
    let plain = promo_media::words::timing_for(&dir, &take, &options, false).unwrap();
    assert_eq!(
        plain.timing.source,
        TimingSource::Transcribed("local".into())
    );
    cleanup(&dir);
}

#[test]
fn a_listener_that_hears_no_better_is_not_asked_again() {
    let (dir, take) = project("worse");
    let asked = Cell::new(0);
    let listen = |t: &Take| {
        asked.set(asked.get() + 1);
        let mut worse = heard(t);
        worse.confidence = 0.0;
        Ok(worse)
    };
    let options = AlignOptions::default();
    let first = timing_with(&dir, &take, &options, false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 1);
    assert_eq!(first.timing.source, TimingSource::Aligned);
    assert!(
        first.timing.extra.contains_key("listened"),
        "{:?}",
        first.timing.extra
    );
    let again = timing_with(&dir, &take, &options, false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 1, "asked again on the next open");
    assert!(again.from_cache);
    cleanup(&dir);
}

#[test]
fn a_sure_alignment_is_never_second_guessed() {
    // The listener is only for an alignment under TRUSTED_FROM; one the
    // aligner is sure of (here: a record stored as sure) is left alone.
    let (dir, take) = project("sure");
    let mut sure =
        promo_media::words::align_file(&take.file, &take.script, &Default::default()).unwrap();
    sure.confidence = 0.95;
    promo_model::word_cache::store(&dir, &take.file, sure).unwrap();
    let asked = Cell::new(0);
    let listen = |t: &Take| {
        asked.set(asked.get() + 1);
        Ok(heard(t))
    };
    let timed = timing_with(&dir, &take, &AlignOptions::default(), false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 0);
    assert_eq!(timed.timing.source, TimingSource::Aligned);
    cleanup(&dir);
}

/// Issue #32: a Lyria take's stamped lines.
fn stamped(mut take: Take) -> Take {
    take.lines = vec![
        (0.4, "Salt on the window".into()),
        (1.6, "and rails humming low".into()),
    ];
    take
}

#[test]
fn stamped_lines_time_an_unsure_song_with_no_transcriber() {
    let (dir, take) = project("lines");
    let take = stamped(take);
    let timed = timing_with(&dir, &take, &AlignOptions::default(), false, None).unwrap();
    let t = &timed.timing;
    assert_eq!(t.source.as_text(), "lines:lyria");
    assert!(promo_media::words::is_line_record(t));
    assert_eq!(
        t.confidence,
        promo_model::speech::TRUSTED_FROM,
        "sure enough for captions"
    );
    // Each line's first word starts on its stamp, its words within it.
    assert!((t.words[0].start - 0.4).abs() < 1e-6);
    assert!((t.words[4].start - 1.6).abs() < 1e-6, "{:?}", t.words[4]);
    assert!(t.words[3].end <= 1.6 + 1e-9);
    // The last line runs the median line's length (1.2 s), held note and all.
    assert!(t.words.last().unwrap().end <= 2.8 + 1e-9);
    cleanup(&dir);
}

#[test]
fn a_transcriber_improves_on_the_lines_once() {
    let (dir, take) = project("lines-then-heard");
    let take = stamped(take);
    let options = AlignOptions::default();
    // Lines first, with no transcriber installed.
    timing_with(&dir, &take, &options, false, None).unwrap();
    // Then one is installed: the line record is heard again, once.
    let asked = Cell::new(0);
    let listen = |t: &Take| {
        asked.set(asked.get() + 1);
        Ok(heard(t))
    };
    let timed = timing_with(&dir, &take, &options, false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 1);
    assert_eq!(
        timed.timing.source,
        TimingSource::Transcribed("local".into())
    );
    timing_with(&dir, &take, &options, false, Some(&listen)).unwrap();
    assert_eq!(asked.get(), 1);
    cleanup(&dir);
}

#[test]
fn a_take_without_usable_stamps_is_as_before() {
    let (dir, take) = project("no-lines");
    // `[:] …` stamps parse to no lines at all.
    let take = Take {
        lines: promo_model::speech::stamped_lines("[:] Salt on the window\n[:] and rails"),
        ..take
    };
    assert!(take.lines.is_empty());
    let timed = timing_with(&dir, &take, &AlignOptions::default(), false, None).unwrap();
    assert_eq!(timed.timing.source, TimingSource::Aligned);
    cleanup(&dir);
}
