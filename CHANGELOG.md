# Changelog

Releases follow `0.MINOR.PATCH` until 1.0: MINOR moves for a new format rung (`minReaderVersion`), a new tool, or user/agent-visible behaviour changes; PATCH is for fixes and packaging updates.

## 0.9.1 — 2026-12-02

- Preserve v0.8+ fields (`Placement.on`/`at`, `SubtitleStyle.runs`/`plate`/`fitWidth`/`placement`, `ParticleRecipe.preset`, `MotionPath.points`, and drawing build extras) across lossy app saves in `promo-model`.
- Skip zero-length stroke emission when a drawing build `draw` transition is at progress `0.0`.
- Gate `transcriber`-only imports in `promo-cli` so builds without the `transcriber` feature compile without warnings.

## 0.9.0 — 2026-12-01

- Video mattes: `maskResourceID` may name a VIDEO — a black-and-white clip of the content's own frame (a person cut out of a camera recording). Its brightness keeps the layer, frame by frame, read at the content's own source time and through its crop, so trims, speed, loops and viewports carry it; `maskInverted` flips it. Any resolution of the same shape will do; `promo validate` names a matte whose aspect differs from the content's, and placement keyframes on one.
- The skill's feature index names animated drawings (`builds`) and masks (`mask`), the video matte included.
- Drawing builds: a drawing's shapes can arrive and leave in `steps`, each with a transition (`fade`, `wipe`, `scale`, `slide`, … and the new `draw`, a stroke drawn as if by pen), at named `anchors` with default times; `hold` holds the finished picture. The drawing then has a length (`fitContent` lasts it), and a layer showing it sets any anchor in its own seconds (`"anchors": {"curve": 2.5}`), so two layers can time one build differently. At rest a build renders exactly as the still drawing. `promo inspect` lists builds, `promo explain` names the step in force, `promo validate` names steps and anchors that point at nothing. `patchResource` and `updateLayer` edit them.

## 0.8.4 — 2026-11-29

- An audio layer's fades are its sound: `fadeIn`, `fadeOut` and a `transitionIn`/`transitionOut` envelope now scale its level in every mix (headless renders and both apps), under its gain keyframes. Until now they changed nothing you could hear, the song's 2 s fade at the end of a story included. A video layer's dissolve stays the picture's (#44).
- `during`'s `lead` and `hold` may be negative, insetting the span: a title card over a hook comes down before the hook ends (#44).
- `promo story`: `hook.fadeOut` (and `hook.tall.fadeOut`) fades the hook over its tail; what follows comes in 0.6 s into the fade, and the title card comes down as the first scene comes up. `song.fadeOut` sets the song's fade. A field `scenes.json` carries that promo story does not read is named in its answer (`hook.fade`) instead of being dropped in silence (#44).

## 0.8.3 — 2026-11-29

- `promo story`: a hook of its own from the song's file (a first-chorus hook before a last-chorus reel song) is written as a WAV of only its stretch instead of a full copy with a cut. The transcriber hears the hook rather than the whole song, so a chorus sung twice lands on the hook's own; and its bytes are not the song's, so the song's timing is never read from the hook's record (#41).

## 0.8.2 — 2026-11-29

- `fitContent` plays out the part a layer plays at its speed: a media cut's stretch (a hook cut of the song file), a resource trim, a sped-up line — no hand-set length (#41).
- A transcription is no longer a "mismatch" (confidence 0.3) for words heard before or after the part its script covers: a song heard whole whose script is its last chorus keeps its confidence, so its captions and song length are made (#41).
- `promo story`: the hook gets karaoke captions; a hook and a song from one file share a take only when the hook plays a stretch of the song's own part, otherwise the hook is a take of its own with its `lyric` (a first-chorus hook before a last-chorus reel song) (#41).

## 0.8.1 — 2026-11-29

- `promo story` follow-ups from a real 12-scene episode (#41): any object in `scenes.json` may carry `"tall": {…}` (or `"wide"`) whose fields replace its own in that cut — a re-shot reel scene with its own lines, camera and pops, a title placed differently; title and end cards take `img` (a picture under them) and `pos` with a safe inset, a narrower fit on a side, and long titles break into balanced lines; the hook and the song take `trimStart`/`trimEnd` and, sharing one file, become two cuts of one resource; `song.sung` (the provider's lyrics text, or a file of it) writes its line stamps onto the take; `voiceSpeed` and a line's `speed`; pop `sfx`, `kind: "shout"`, song `pops` and a `pulse` for its stills; a `bed` looped under the show and ducked by every line.
- A take's `sung` line stamps are read on a take with no provider too (an already-bought song imported as a file, #32).
- Validate no longer says a take's words are "never heard" when another layer playing the same file hears them (a hook cut and the song).

## 0.8.0 — 2026-11-29

- `promo story` / `promo_story` (#41): a dialogue show from one data file — a title over the hook, a still per scene over its voice lines (chained with `after`, played out), camera moves landing on words, tags, cards, stickers and particles on words, the song with its stills over its lines and an end card on its last — cut 16:9 or 9:16 (the `reel` scenes, their `tall` pictures). Everything is timed on speech positions, so the project re-times itself when a take changes. A layer's own length may now end on its own take's words (a song cut after its last line).
- Paper cards (#42): a caption's `runs` (each its own size, colour and weight — a two-colour headline over a byline), a `plate` of paper behind it (`indexCard` ruled with a torn foot and a shadow, a kraft `tag`, `tape`), `fitWidth` to shrink the type to a width, and `rotation` on captions. Deterministic paper grain, read back identical across renders.
- Built-in stickers (#43): 37 original flat props (sun, star, magnifier, footprints, brain, sieve, note, cassette, rocket, globe, lightbulb, gear, marks…) as vector resources, every shape its own element for the SVG pop-in: `promo sticker list | add <project> <name> [--colors accent=RRGGBB,…]`, and `sticker` on `promo_upsert_layer`.
- Particle presets (#43): `"preset"` on a particle recipe — confetti, sparks, snow (the apps' own), stars, dust, spray, embers, bubbles — with every field written beside it winning. Validate names an unknown one.
- Inline routes (#43): `"motionPath": {"points": [[x, y], …]}` bends a move along straight legs with no path resource — a hop, a zigzag, footprints stepping — fitted like a drawn path.
- Overlays on the art (#28): a placement with `"on": "<scene layer>", "at": [x, y]` keeps a picture, drawing or particle field (by its emitter) on that point of the scene's art as the scene's viewport pans and zooms, through the ramp; `offset` nudges in canvas pixels. Measured on rendered frames against the scene's own drawing of a marker, within 1.5 px before, during and after a push-in. Validate names an `on` with no picture to sit on.
- Lyria songs timed by the lines Lyria stamps in its answer (#32): with no transcriber installed, a song the aligner is unsure of takes its timing from `speech.sung`'s `[2.7:]` stamps — each line from its stamp, its words spread within it, `lines:lyria` at 0.6, so captions by line and sentence positions are made. On the reporter's song, 117 of 135 words within 0.3 s of their faster-whisper run. A transcriber installed later improves on it once. Empty stamps (`[:]`) are ignored.

## 0.7.0 — 2026-11-28

- A local transcriber (#36): OpenAI's Whisper in native Rust (candle, Metal on macOS), installed once with `promo transcriber install` (small.en, 969 MB; `small` for other languages, `base.en`). A take the aligner lands under 0.6 — a sung lyric, a voice it cannot follow — is heard by it and mapped onto the script as `transcribed:local`, stored, so captions and karaoke are made where they used to be dropped. `promo words --transcribe local [--sung] [--model]`, and `transcribe: "local"` on `promo_words`. A take with only a `transcript` (a song, an imported recording) is heard as singing: 24 s windows every 12 s, no prompt. On a Lyria song it times the lyric as the reporter's faster-whisper run did (121 of 135 words within 0.1 s), and on Kokoro takes it starts words a median 0.045 s from the voice's own timing.
- `promo_transcribe` works headless with no whisper-cli: the local model's words grouped into cues.
- MP3 and FLAC are decoded in Rust (symphonia), sample for sample as ffmpeg decodes them: words, beats and loudness of a song need no ffmpeg. AAC and the rest still go through ffmpeg.
- The Docker image has a `/whisper` volume (`PROMOSHOT_WHISPER_MODELS`).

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
