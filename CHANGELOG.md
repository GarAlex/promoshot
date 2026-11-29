# Changelog

Releases follow `0.MINOR.PATCH` until 1.0: MINOR moves for a new format rung (`minReaderVersion`), a new tool, or user/agent-visible behaviour changes; PATCH is for fixes and packaging updates.

## 0.6.0 — 2026-11-28

- `gemini` narration on the Google key (the Gemini API, as Lyria): a fixed roster of 30 voices, no Cloud TTS setup (#33).
- Dialogues: lines sharing `speech.dialogue` are voiced two speakers to a request and cut back into one take per line at the pauses, each line then a take like any other — no splitter, no `promo words --import` (#40). `speech.runHash` is the request's receipt; editing a line re-voices its request. `promo_speak` check counts the Gemini requests.
- `promo_speak`'s tally no longer counts a request's note as a narration.

## 0.5.0 — 2026-11-28

- Audio, the same samples in every host: a dynamic `deesser`, a lookahead `limiter` (with one, `normalize` reaches its target on peaky speech), compressor `makeupDb` (#34, #37).
- `promo loudness` / `promo_loudness`: integrated LUFS, loudness range, sample and true peak per layer and for the mix, with a `--target` gate (#38).
- Media measured on open (durations, pixels, clip sizes), `resource add` for sounds, `promo doctor`, a README Requirements section (#39).
- `during: {"layers": [...]}` places a layer over other layers' span; with `after` and `fitContent` a dialogue show lays out with no seconds written. `promo chapters` prints a description-ready chapter list.
- Generated captions sync to their own layer (#29); "cuts mid-word" only judges a layer's own take.
- Downloads trust `PROMOSHOT_CA_BUNDLE` / `SSL_CERT_FILE`; `PROMOSHOT_SOUNDS_MIRROR` (#30). Broken Q8 Kokoro audio is refused and the fix named; the FP32 `kokoro-en` package stands in for it (#31). Volume taper documented (#35).

## 0.4.9 — 2026-11-27

- Updated `local-tts-core` to `69dcba0da` (core, catalog, Kokoro/Piper/VITS, and English pronunciation fixes).
- `promoshot-mcp`: added `--version` / `-V` and `--help` / `-h` flags.
- Docker image: created writable `/music` (`PROMOSHOT_MUSIC_MODELS`) and `/sounds` (`PROMOSHOT_SOUNDS`) mountpoints for the non-root `promoshot` user and verified them in the release smoke test.
- Release CI: added a macOS tarball smoke test (`promo --version`, `promoshot-mcp --version`, `ProductCard.promo` still render).
- Docs & metadata: added `rust-version`, `repository`, and `homepage` to `Cargo.toml`; updated `README.md` (crates table, rung 51, Docker volumes) and `promoshot.pad.xml` (`3.3`).

## 0.4.8 — 2026-11-23

- Multi-language projects (`languages`, `promo strings`, `--language` renders), Lyria song support, normalize measured over played ranges, and issues #21–#27.

## 0.4.7 — 2026-10-28

- Fixed Linux release tarball publication.

## 0.4.6 — 2026-10-28

- SVG as a vector resource (`promo-svg`, `promo resource add`), bundled CPU Vulkan (`lavapipe/`) for headless Linux tarballs.

## 0.4.5 — 2026-10-25

- Audio layers can play a video resource's sound; overshoot (bouncy/elastic) easings.

## 0.4.4 — 2026-10-23

- Google word marks on narration; keyless local voices (`local-tts`) wired for the apps.

## 0.4.3 — 2026-10-22

- Swap transitions preserve the outgoing picture.

## 0.4.2 — 2026-10-22

- Composition swaps, looping audio, per-layer ducking depth/speed, imported word timings.

## 0.4.1 — 2026-10-21

- Speech aligner pauses at script punctuation (#10).

## 0.4.0 — 2026-10-21

- Speech-sync timing (`promo words`, word-timed captions, layer snapping to words/sentences).
