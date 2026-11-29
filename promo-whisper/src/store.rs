//! Where the transcriber's model lives and how it gets there: one package
//! per Whisper size, exactly the four files it reads, pinned to a Hugging
//! Face commit with their sizes and SHA-256, installed with the music
//! model's resumable, verified download (`promo_music::store`).

use std::path::{Path, PathBuf};

pub use promo_music::store::{File, Package, Progress};

/// The model a transcription uses when none is named.
pub const DEFAULT: &str = "small.en";

struct Pinned {
    package: Package,
    repo: &'static str,
    commit: &'static str,
}

static SMALL_EN: [File; 4] = [
    File {
        path: "model.safetensors",
        bytes: 966_992_008,
        sha256: "6014ac49b506df900f66f4aca6b0801eed7245594ace97bcaf73e0ae5b863066",
    },
    File {
        path: "config.json",
        bytes: 1_943,
        sha256: "3441094addfb2a31ef62ea117e95bd6e437bbad8e93d3697fe420a4a6d3603a5",
    },
    File {
        path: "generation_config.json",
        bytes: 1_931,
        sha256: "aad4e18c0fb1d063c5b38b4080cec3c4c8cdfff95e1de4797013470654a5a72a",
    },
    File {
        path: "tokenizer.json",
        bytes: 2_405_679,
        sha256: "5eb60cec1e77aeeb6869a2bb5a8e01a84c3fe5d072d75369343021fe6f5310d0",
    },
];

static SMALL: [File; 4] = [
    File {
        path: "model.safetensors",
        bytes: 966_995_080,
        sha256: "1d7734884874f1a1513ed9aa760a4f8e97aaa02fd6d93a3a85d27b2ae9ca596b",
    },
    File {
        path: "config.json",
        bytes: 1_967,
        sha256: "e6a2b489da1b5aed65a8eb8d1e7466fa867ad5643a8bc138ba708bd56b2875c4",
    },
    File {
        path: "generation_config.json",
        bytes: 3_868,
        sha256: "71565b8ef50d0bf7a1193ed4bbed195b94e70c18894d81bba2f1233dcec3ab53",
    },
    File {
        path: "tokenizer.json",
        bytes: 2_480_466,
        sha256: "27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
    },
];

static BASE_EN: [File; 4] = [
    File {
        path: "model.safetensors",
        bytes: 290_401_888,
        sha256: "d4dd5542fd6a1d35639e21384238f3bfe6c557c849d392b5905d33ee29e71db5",
    },
    File {
        path: "config.json",
        bytes: 1_937,
        sha256: "160c1df40a60d4ef5a6014d536fd845c33aabfd1f318458ac7f87cfe91ebbe76",
    },
    File {
        path: "generation_config.json",
        bytes: 1_531,
        sha256: "c5750f05d94777579e00ce26ef65e5d87c108439f90e3ac519df2587b9d5d41f",
    },
    File {
        path: "tokenizer.json",
        bytes: 2_405_679,
        sha256: "5eb60cec1e77aeeb6869a2bb5a8e01a84c3fe5d072d75369343021fe6f5310d0",
    },
];

/// openai/whisper-* at the commits the port was verified against
/// (2026-11-28). MIT.
static CATALOG: [Pinned; 3] = [
    Pinned {
        package: Package {
            id: "small.en",
            title: "Whisper small, English (244M)",
            license: "MIT",
            source: "https://huggingface.co/openai/whisper-small.en",
            files: &SMALL_EN,
        },
        repo: "openai/whisper-small.en",
        commit: "e8727524f962ee844a7319d92be39ac1bd25655a",
    },
    Pinned {
        package: Package {
            id: "small",
            title: "Whisper small, multilingual (244M)",
            license: "MIT",
            source: "https://huggingface.co/openai/whisper-small",
            files: &SMALL,
        },
        repo: "openai/whisper-small",
        commit: "973afd24965f72e36ca33b3055d56a652f456b4d",
    },
    Pinned {
        package: Package {
            id: "base.en",
            title: "Whisper base, English (74M)",
            license: "MIT",
            source: "https://huggingface.co/openai/whisper-base.en",
            files: &BASE_EN,
        },
        repo: "openai/whisper-base.en",
        commit: "911407f4214e0e1d82085af863093ec0b66f9cd6",
    },
];

pub fn catalog() -> impl Iterator<Item = &'static Package> {
    CATALOG.iter().map(|p| &p.package)
}

fn pinned(id: &str) -> Result<&'static Pinned, String> {
    CATALOG.iter().find(|p| p.package.id == id).ok_or_else(|| {
        format!(
            "unknown transcriber model {id:?} (known: {})",
            catalog().map(|p| p.id).collect::<Vec<_>>().join(", ")
        )
    })
}

pub fn package(id: &str) -> Result<&'static Package, String> {
    pinned(id).map(|p| &p.package)
}

/// Where transcriber models are installed: `PROMOSHOT_WHISPER_MODELS`,
/// else beside the music models — `…/PromoShot/Whisper` on macOS and
/// Windows, `…/promoshot/whisper` on Linux.
pub fn models_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("PROMOSHOT_WHISPER_MODELS").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let music = promo_music::store::models_dir();
    let leaf = if cfg!(any(target_os = "macos", windows)) {
        "Whisper"
    } else {
        "whisper"
    };
    music
        .parent()
        .map_or_else(|| PathBuf::from(leaf), |p| p.join(leaf))
}

pub fn package_dir(dir: &Path, id: &str) -> PathBuf {
    dir.join(id)
}

/// Whether every file of `id` is present at its pinned size (the hashes
/// were checked at install).
pub fn installed(dir: &Path, id: &str) -> bool {
    package(id).is_ok_and(|p| {
        let root = package_dir(dir, p.id);
        p.files
            .iter()
            .all(|f| std::fs::metadata(root.join(f.path)).is_ok_and(|m| m.len() == f.bytes))
    })
}

/// The installed models, in catalog order.
pub fn installed_models(dir: &Path) -> Vec<&'static str> {
    catalog()
        .filter(|p| installed(dir, p.id))
        .map(|p| p.id)
        .collect()
}

/// A file's download URL.
pub fn url(id: &str, file: &File) -> Result<String, String> {
    let p = pinned(id)?;
    Ok(format!(
        "https://huggingface.co/{}/resolve/{}/{}?download=true",
        p.repo, p.commit, file.path
    ))
}

/// Downloads `id` into `dir`, verified, resumable (see
/// `promo_music::store::install_from`).
pub fn install(
    dir: &Path,
    id: &str,
    progress: &mut dyn FnMut(Progress),
    cancel: &dyn Fn() -> bool,
) -> Result<PathBuf, String> {
    let p = package(id)?;
    let url_of = |f: &File| url(id, f).unwrap_or_default();
    promo_music::store::install_from(dir, p, &url_of, progress, cancel)
}

/// Removes an installed model. Ok(true) when something was removed.
pub fn remove(dir: &Path, id: &str) -> Result<bool, String> {
    package(id)?;
    let mut removed = false;
    for d in [package_dir(dir, id), dir.join(".partial").join(id)] {
        if d.exists() {
            std::fs::remove_dir_all(&d).map_err(|e| format!("remove {}: {e}", d.display()))?;
            removed = true;
        }
    }
    Ok(removed)
}

/// `<program> transcriber [list | install [<id>] | remove <id>]`.
pub fn command(program: &str, args: &[String]) -> Result<String, String> {
    let dir = models_dir();
    let usage = format!(
        "usage: {program} transcriber [list | install [{}] | remove <model>]",
        catalog().map(|p| p.id).collect::<Vec<_>>().join(" | ")
    );
    match (args.first().map(String::as_str), args.get(1)) {
        (None | Some("list"), None) => {
            let mut lines = vec![format!("transcriber models in {}:", dir.display())];
            for p in catalog() {
                lines.push(format!(
                    "  {:<9} {:<2} {:>4} MB  {}  {}{}",
                    p.id,
                    if installed(&dir, p.id) { "✓" } else { "-" },
                    p.bytes() / 1_000_000,
                    p.title,
                    p.license,
                    if p.id == DEFAULT {
                        "  (the default)"
                    } else {
                        ""
                    }
                ));
            }
            Ok(lines.join("\n"))
        }
        (Some("install"), id) => {
            let id = id.map_or(DEFAULT, String::as_str);
            let mut shown = 0u64;
            let path = install(
                &dir,
                id,
                &mut |p| {
                    let percent = (p.done * 100).checked_div(p.total).unwrap_or(0).min(100);
                    if percent >= shown + 5 {
                        shown = percent;
                        eprintln!("{id}: {percent}% of {} MB", p.total / 1_000_000);
                    }
                },
                &|| false,
            )?;
            Ok(format!(
                "{id}: installed and verified at {}",
                path.display()
            ))
        }
        (Some("remove"), Some(id)) => Ok(if remove(&dir, id)? {
            format!("{id}: removed")
        } else {
            format!("{id}: not installed")
        }),
        _ => Err(usage),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_is_pinned_whole() {
        for p in catalog() {
            assert_eq!(p.files.len(), 4, "{}", p.id);
            for f in p.files {
                assert_eq!(f.sha256.len(), 64, "{} {}", p.id, f.path);
                assert!(url(p.id, f).unwrap().contains("/resolve/"), "{}", p.id);
            }
        }
        assert!(package(DEFAULT).is_ok());
        assert!(package("large").unwrap_err().contains("small.en"));
    }
}
