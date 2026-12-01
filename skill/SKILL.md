---
name: promoshot
description: Author and render PromoShot .promo video projects (App Store shots, promo reels, slideshows) via promoshot-mcp or the promo CLI. Use when the user wants a promo video, marketing screenshot, device-framed app demo, or to edit a .promo folder — headless via promoshot-mcp/CLI, or through the PromoShot app's automation server.
---

# Authoring PromoShot projects

A PromoShot project is a **folder named `<Name>.promo`**: `metadata.json`
plus `Resources/` holding the media it names. The file is the interface —
everything below writes, checks, or renders that file, and a project you
author here opens in the PromoShot apps unchanged — in PromoShot 3.0 and
later. The App Store's 2.3.1 reads projects up to `minReaderVersion` 17
and has no `--mcp-stdio`; a project that needs more tells it "Update
PromoShot to open it". Say so when a person on 2.3.1 cannot open your work.

**The task, and the first call:**

| The task | First call |
|---|---|
| A show from pictures or clips | `promo_slideshow` |
| A new project, built up by hand | `promo_workspace`, then `promo_init` |
| One layer added or changed | `promo_upsert_layer` |
| Motion: a push-in, a Ken Burns, a ramp | `promo_upsert_keyframe` |
| Anything else — delete, reorder, wipe, swap, trim | `promo_apply` |
| What a source file holds | `promo_media_probe` (then `_filmstrip`, `_turntable`) |
| A field you do not know | `promo_schema_full {"topics": ["<word>"]}` |
| Is it right? | `promo_validate`, then `promo_render_frames` |
| Why is that layer there? | `promo_explain` |
| The file to hand over | `promo_render_video` (or `_gif`, `_still`) |

## Two modes, and they are not the same job

**Nobody watching** (the headless server, the CLI): the file is yours.
Write `metadata.json` directly, validate, look, render. That is what the
rest of this document assumes.

**The project is OPEN in the PromoShot app**: the file is SHARED, not
yours. Write through `promo_upsert_layer`, `promo_upsert_keyframe` and
`promo_apply` instead. Those three go through the person's live document:
their unsaved work is folded in first, your change lands as ONE step in
their own undo history — they can ⌘Z you — and with "Ask before applying"
on it stages as a proposal they accept, rather than a write. A whole-file
write carries only a RESULT; a command carries the INTENT, which is what
lets the editor redraw one row instead of reloading, and hand the person
one reversible step instead of an opaque adoption of everything.

How to tell which mode you are in: the app's server offers `promo_open`,
`promo_context` and `promo_list_projects`, and declares `resources`; the
headless one offers none of those. `promo_context` then says which
projects are actually open, which layer is selected, where the playhead
is, and whether Ask before applying is on. Read it before your first
write, not after. The detail is under "With the app attached" below.

## Reaching the tools

Two servers, one contract: the PromoShot APP's — the person's live
document, their undo, their proposals, a window they watch — and the
HEADLESS one, `promoshot-mcp`, with the `promo` CLI beside it — nobody
watching, the file is yours. Check what is here, in this order, and use
what is here. How it got there is not your concern.

1. **Registered.** Tools named `promo_*` in the session — use them. A
   tool carries its server's registered name as a prefix, so both may
   be present side by side (`promoshot` for the app, `promoshot-headless`
   for the binary); `promo_context` is answered only by the app's.
2. **On PATH.** `command -v promo promoshot-mcp`. Found: the `promo`
   CLI works from the shell NOW, no registration needed —
   `promo schema | validate | inspect | still | frames | video | gif`,
   the tools' contract argument for argument, plus the authoring tools
   as verbs (`promo upsert-keyframe <project> --args '<the tool's JSON>'`,
   likewise `init`, `upsert-layer`, `apply`, `slideshow`, `explain`,
   `diff`) with the tools' defaults — and
   `claude mcp add promoshot-headless -- promoshot-mcp` gives the next
   session the tools themselves (or the image:
   `claude mcp add promoshot-headless -- docker run -i --rm -v
   "<your projects>:/projects" ghcr.io/garalex/promoshot-mcp`).
3. **The app installed.** `/Applications/PromoShot.app`, or
   `mdfind "kMDItemCFBundleIdentifier == 'com.writea.revoice'"`. Found:
   `claude mcp add promoshot -- "/Applications/PromoShot.app/Contents/MacOS/PromoShot" --mcp-stdio`
   gives the next session its tools (the app opens itself when a
   session needs it, no token to paste; Settings ▸ Automation copies
   that line, and a config block for other clients); THIS session
   reaches it directly, rung 5.
4. **Both here.** The prompt says — follow it. A project the person
   has open in the app — the app's. Otherwise ASK the person: in the
   app, where they watch and can undo, or headless, where nothing is
   watching and the file is yours. That is their call, not a default.
5. **The app, mid-session.** Streamable-HTTP JSON-RPC at
   `http://127.0.0.1:8765/mcp` (the port the app wrote is
   `defaults read com.writea.revoice PromoMCPPort`), the bearer token in
   the app's own defaults — `defaults read com.writea.revoice
   PromoMCPToken`. `initialize`, then `notifications/initialized`, then
   `tools/call` — the same tools, the same arguments, one POST each:
   `curl -s http://127.0.0.1:8765/mcp -H "Authorization: Bearer $T"
   -H 'Content-Type: application/json' -d '{"jsonrpc":"2.0","id":1,
   "method":"tools/call","params":{"name":"promo_context","arguments":{}}}'`.
   The app not running? `open -b com.writea.revoice` launches it, and
   with automation once switched on the server comes up with it — poll
   the endpoint until a POST without a token answers 401 (listening),
   then call. This is the person's app and the person's token on the
   person's machine: a bridge for a session that started before the
   server was registered, not a way around asking to enable automation.
6. **Nothing here.** Do not install anything. Point the person at the
   instructions — <https://github.com/GarAlex/promoshot#connect-an-agent>
   — and stop: putting the app or the pair on the machine is theirs to
   do. (`promo skill install` puts this skill where every agent tool on
   the machine reads it, once the pair is there.)

Do not guess a port, a path or a token: the app's Automation page and
its defaults are the source of the first, the person of the second.

## The loop

1. **Learn the format** — `promo_schema` once: the authoring subset plus
   six complete, validated recipes (a device-framed product card, two
   clips under a wipe, a Ken Burns push with a lower caption, a 9:16
   re-stamp, a beat-cut stills slideshow, a narrated slideshow with one
   slide per sentence and karaoke captions). `promo_schema_full` is the whole format when a field is not
   in the subset; `promo_schema_types` is a generated, types-only JSON
   Schema to fill structured output against.
2. **Look at the footage first** — the senses, before composing:
   - `promo_media_probe` — container, duration, streams, fps, display
     rotation, channels. On a `.glb`: its material slots (what a
     `materials` binding may name), clips and bounds.
   - `promo_media_turntable` — a `.glb` seen from N yaws round it, one
     PNG contact sheet with each cell's yaw. Look before choosing a
     model layer's camera.
   - A device needs no tool and no file: a model resource whose
     `recipe` is `{ "device": { "kind": "phone" } }` (tablet, laptop)
     is built at load with `Body` and `Screen` slots, and a `Deck` on
     the laptop. A screenshot or a screen recording bound to `Screen`,
     the accent on `Body`, a camera keyed to turn it: the device shot,
     as a model.
   - `promo_media_filmstrip` — a contact sheet of a SOURCE clip, with the
     time each cell samples. Read it before deciding what a clip shows.
   - `promo_media_silences` — silence spans and their inverse; cuts and
     captions land on those boundaries.
   - `promo_media_scenes` — scene-change cuts and the shots between
     them; the cut list when the footage has no silence gaps.
   - `promo_loudness` (headless) — LUFS, loudness range and true peak per layer
     and for the whole mix, with a `target` check. Narration under music
     wants a `normalize` and a `limiter` on the voice; check the mix here
     before rendering.
   - `promo_beats` — a song's tempo, beats, downbeats and
     sections; on a project it is cached in `Resources/.beats/` and stays
     the answer (the app measures into the same cache when it opens the
     project). Point `compositionSettings.beatClock` at the song and times
     can say `{"beats": 2}` — cut a slideshow to it with the beat-cut
     recipe. A `bpmHint` is kept on the song for every later measure
     (`clearHint` drops it); state a `beatGrid` only to override a measure
     you checked by ear — it sets tempo and offset, the sections stay
     measured. promo_schema_full topic `beats`.
   - `promo_words` — when each word of a narration is said, and its
     sentences: a take's timing record, cached in `Resources/.words/` —
     the provider's or the local voice's own timing when the take was
     bought, else the take aligned to its script offline (no model, no
     key). `file` + `script` for a bare recording; `timeline` adds the
     times on the output timeline. A take the aligner is unsure of (under
     0.6: a song under its mix, a voice it cannot follow) is heard by the
     local transcriber when one is installed — `promo transcriber
     install`, once — and stored as `transcribed:local`;
     `transcribe: "local"` asks it outright (`sung` for singing).
     `transcribe` openai|elevenlabs spends the person's key — only when
     asked, `check` first. A recording voiced
     elsewhere with word timings (edge-tts WordBoundary events, or
     [{text,start,end}]) hands them over with `import` (a file) — exact
     karaoke, no alignment. Times can then
     say `{"word": 12, "of": "intro"}` or `{"sentence": 2, "of": "intro"}`,
     a layer `during` a sentence, a caption reveal `sync` on the take,
     `captions` on the voice-over layer, a sequence `per` sentence — the
     narrated recipe; promo_schema_full topics `speech` and `speech cuts`.
     validate lists "Speech times" with the word each value landed on.
   - `promo_transcribe` — a transcript with timings, the draft captions
     are cut from (headless: the local Whisper, `promo transcriber
     install`, or whisper-cli + WHISPER_MODEL; the app uses Apple's
     recognizer; without either, captions are typed).
   The repo's `examples/media/talktrack.mp4` is a practice clip whose
   silences and cuts are both real.
3. **Author** — an illustrated dialogue episode (scenes of voice lines
   over a picture, a camera landing on words, tags and stickers that pop
   on words, a song with stills) is ONE data file: `promo_story`
   (`promo story <out> --scenes scenes.json --cut wide|tall`) writes the
   whole project, timed on speech positions, both cuts from one file.
   Otherwise `promo_slideshow` is the wizard — the apps' own, one
   implementation: pictures and clips in, a complete show out — classic,
   carousel, or an App Store listing sized by the store: one device that
   moves between the shots (a 3D body by default, the drawn frame with
   `body: "slab"`; `arrangement`, `turns`, `angle`, `material`), a
   headline per shot in the room it leaves. A `caption` on any slide
   becomes its words (the listing's headline, a lower third otherwise);
   `narration: true` adds a draft voice per slide for `promo_speak`;
   `music` (a song) cuts a classic show to its beats — `beatsPerSlide` (a
   number, or a list cycled), `startOn` downbeat or the song's first beat —
   the beat-cut recipe's shape: hard cuts (a transition, if asked, a quarter
   beat), the show ending with its last slide. The
   answer carries the glance like every authoring tool — then refine it
   with the tools below. `promo_init` lays the folder, canvas, palette,
   background; `promo_upsert_layer` adds an image/video/caption with a
   placement, a fadeIn, a device frame — media copied in, sizes and
   durations probed, the composition re-stretched every call; and
   `promo_upsert_keyframe` is the MOTION: one keyframe, created or
   merged — a second placement keyframe is a push-in, viewport
   keyframes are a Ken Burns ride, colorHex ramps a background — and a
   created keyframe's ramp defaults to span from the previous one,
   which is what a push-in means. Updating by id changes only what you
   pass; hand-added keyframes survive. Everything else the format can
   say goes through `promo_apply`: a batch of the editor's own commands
   as ONE atomic step — delete, move, retime, a wipe or any transition
   (`updateLayer` with a merge patch: only the fields you pass change,
   null removes), a swap (`upsertKeyframe` with `resourceID` and a
   `transition`), a trim (`patchResource` — the layers that played the
   whole resource follow the new length and the background stretches
   over them; a layer you shortened yourself keeps its length), a
   canvas change (`patchSettings`), the timeline's markers and chapters
   (`setMarkers`, the list replaced whole), waits and motion paths
   (keyframe fields). The tool names every command and what each takes;
   the SHAPES it refers to — a layer, a resource, a keyframe — are in
   `promo_schema_types`, their prose in `promo_schema_full`. Ids are the file's own. Hand-editing the JSON
   stays first-class for anything a recipe shows. The authoring tools and validate each
   answer with a small thumbnail ATTACHED — a keyframe's glance looks
   where the motion arrives; the others sample the touched layer's
   midpoint, past its fadeIn — and write the same image to
   `<Name> Exports/preview.png` beside the project. Look at it before
   the next edit; it is the editor viewport. (`preview: false` turns it
   off.)
4. **Check** — `promo_validate` runs the renderers' own parser, and its
   first word is the verdict. `NOT OK` lists what will not render or has
   no effect — a field nothing reads (with the name that was meant), a
   value that does nothing where it is, missing media; fix those first.
   `ok` means it renders; any warnings after it are the renderer's quiet
   adjustments, named before you see them in pixels. `promo_inspect` summarizes what is in the project —
   canvas, each layer with its ID (the handle the upsert tools take,
   spelled as the file spells it), undefined colours, missing media.
   `promo_explain` is the debugger: the renderer's OWN numbers at a
   moment — visible and why not, the rect on the canvas, the keyframes
   bracketing the time — when a layer is not where you meant. `promo_diff`
   reads the other author's turn: copy `metadata.json` aside before a
   person edits, then diff against the copy.
5. **Render** — `promo_render_frames` FIRST and often: bare, it samples
   twelve moments across the piece, tiles them into one contact sheet and
   attaches it as an image, which is the cheapest way to catch a
   mis-aimed viewport, an empty frame or an invisible caption. Name
   `times` for exact moments. `promo_render_still` when one moment is
   the question. Then `promo_render_video` for the mp4 or
   `promo_render_gif` for the looping preview. A render lands BESIDE
   the project, in `<Name> Exports/` (never inside the `.promo`), and
   returns paths; only the sheet and the authoring tools' glance return
   pixels.

Narration: `promo_voices` lists a provider's voices (pick a voiceID
from it); `promo_speak` synthesizes every resource whose `speech.text`
says something, spending the person's OWN provider key — headless from
the OS keyring, where the person registers it once with
`promoshot-mcp key set <provider>` (the key is read from stdin, never
from an argument), else — where there is no keyring, a container — from
a secrets file (`/run/secrets/OPENAI_API_KEY`, or the path in
`OPENAI_API_KEY_FILE`; likewise ELEVENLABS and GOOGLE), never from an
environment variable; in the app from the person's Keychain. No tool takes a key and none ever shows one.
A conversation is `"provider": "gemini"` lines sharing a `speech.dialogue`
id (each its own resource, `speaker` naming who says it): promo asks it two
voices to a request and cuts one take per line — never split a take or
import its words yourself (`promo_schema_full {"topics": ["dialogue"]}`).
Before planning a narrated piece, ask `promo_speak {"check": true}`
(with or without a project): it spends nothing and says, per provider,
whether a key is present and what a real call would synthesize —
ready, blocked, or nothing to do. A real call checks every pending
narration's key BEFORE buying anything, and writes each receipt back
the moment it is paid for. Unchanged text is reused by receipt, never
billed twice.
**Without a key a narration gets a SILENT PLACEHOLDER**: `promo_speak`
writes a silent MP3 of the estimated length (syllables, pauses and
numbers counted per writing system, calibrated by this project's own
takes in that voice), marks `speech.placeholder: true` and keeps no
receipt — so time the cut against it, and the next `promo_speak` with a
key voices it at nearly the same length. It exports silent:
`promo_validate` names every placeholder. Never present a placeholder as
spoken narration; `placeholder: false` refuses instead. A recorded voice
file in `Resources/`, referenced as an ordinary audio resource, is the
other honest route.

**Local voices need no key** (headless only, for now): provider `local`,
voiceID `<package>/<speaker>` — `kokoro-en-q8/af_heart` is the default and
the best, with 27 more Kokoro voices (`af_bella` next; `am_michael` and
`am_puck` for a male voice; `bf_emma`, `bm_george` British, read with
American pronunciation); `promo_voices` lists them graded, best first.
`kitten-nano-en/Luna` and seven others are smaller. English only.
The audio is the person's to publish (Apache-2.0 weights), and nothing is
spent. A package must be installed once by the person —
`promoshot-mcp voices install kokoro-en-q8`; `promo_speak {"check": true}`
says when one is missing, and `promo_voices {"provider": "local"}` marks
each voice installed or not. A word the dictionary lacks (a product name)
is GUESSED, and `promo_speak` lists each guess as a lexicon line: listen, and
if one is wrong put the corrected line in the project's
`Resources/pronunciations.dict` (CMU format: `PROMOSHOT  P R OW1 M OW0 SH
AA2 T`), then call `promo_speak` again — editing that file re-voices the
project's local takes. Symbols
like `&`, `…` and digits inside words (`MP4`) need spelling out too.

Music beds and sound effects can be AUTHORED: an audio resource with a
`midi` block (step lanes, notes in beats, GM programs, an effect preset,
or an imported `.mid`; `promo_schema_full {"topics": ["midi"]}`) that
`promo_midi` renders to a WAV with its own `beatGrid` — a loop exactly its
bars. It needs the sound bank once (`promoshot-mcp sounds install
generaluser`); an unchanged block is reused. A track can also be a
GENERATED layer (`promo_midi {"generate": {"track": "Rhodes", "caption":
"warm Rhodes comping"}}`): the music model (lego) hears the MIDI and adds
it, refused when off the grid or off the chords (try another seed). It
needs the music model installed once by the person (`promoshot-mcp music
install ace-step-base`, 6.3 GB; the Mac app downloads it in Settings ▸
Music); without it `promo_midi` says so. After a MIDI edit validate says
the layer's context changed; regenerate only if asked. The app's server
has no `promo_midi`: there, set the `midi` block with `promo_apply` and
the app renders the take itself once a layer uses it.

The `promo` CLI is the same contract (`promo schema | validate | inspect |
still | frames | video | gif`, and the authoring tools as verbs taking the
tool's arguments as `--args '<json>'`), and `promo_workspace` names a
folder for new projects. `promo video` is resumable: a killed render, run
again with the same command, finishes from its last segment (kept in
`<out>.promo-parts/`); `--from/--to` take seconds or frames (`375f`). On a
Linux box with no GPU, "no GPU adapter available" lists what was tried
and the fix — say that line to the person, never install drivers yourself.

## The rules, and where the rest lives

The schema is the reference; this is the index and the judgment. Ask for
a feature's own section rather than the whole 73 KB —
`promo_schema_full {"topics": ["particles", "route"]}` is about 3 KB;
`"core"` is the essentials (5 KB), and every other section, none over
5 KB, answers to the words its heading names — `keyframe`, `placement`,
`timing`, `captions`, `palette`, `mask` and the feature words below.
`promo_schema_types {"types": ["ProjectLayer"]}` is one struct's shape.

**The rules that are only here:**

- **A keyframe ramps only in the `transitionDuration` before it** (0.5 s
  when absent): the value HOLDS until that ramp begins. For a continuous
  move from one keyframe to the next, set it to the gap between them —
  `promo_upsert_keyframe` does that for you; hand-written JSON does not.
  Stills at 25% and 75% of a gap that look identical mean exactly this.
- **Camera distance is perspective, not size.** A model layer's box is
  refitted to its `placement`/`zoom` at any camera, so distance and
  `fov` change the drawing, not how big it is. To push in, key `zoom` or
  `placement` — in canvas PIXELS, never fractions of the canvas.
  A STAGE whose camera aims (`target`) or flies a route frames its own
  shot, and there distance decides what is cut. **Say the move, not the
  numbers:** `promo_apply` with
  `{"kind": "cameraMove", "layerID": "stage", "move": "pushIn", "at": 1,
  "duration": 2}` — moves `pushIn`, `pullOut`, `reveal` (in close and
  turned 30°, out to wide), `orbit` and `rise` (by `degrees`, 90 and 25
  by default; these also work on a lone model). It writes two ordinary
  keyframes you can inspect and retime. By hand, say the size in words:
  `"camera": { "framing": "closeUp", "target": "center" }` — `wide`,
  `medium`, `closeUp` — and the engine solves a distance that keeps the
  subject whole. `promo_validate` names the member, the seconds and the edges
  when a move still cuts it off — run it before rendering a camera
  move; `promo_explain` at one moment gives each member's `inFrame`
  (`whole`, `cut` with its edges, `fillsFrame`). A push INTO a body
  until it covers the frame is a flight, not a finding.
- **A caption moves by keyed `placement`** — anchor and offset on its
  keyframes; the box travels between them. Its size is its `fontSize`
  (points, never a zoom factor), and shifts do not move a placed caption.
  A caption the app saved keeps its words and style on a caption
  RESOURCE, which wins over the layer's own fields (`promo_explain` says
  `styleLivesOn`): `promo_upsert_layer` and `updateLayer` write there for
  you; hand-editing the layer's `captionStyle` in metadata.json does not.

- **Ids are unique strings.** Short mnemonics — "bg", "clip", "k0" — are
  fine and are the handles the tools take; the apps keep them as written.
  A file an older app opened may carry minted UUIDs with your spellings
  under `handles`: `promo_inspect` lists `<uuid> … ← deck`, and every
  tool takes either the UUID or `deck`.
- **Never guess `minReaderVersion`.** The tools compute it from what the
  file uses whenever they write; for a file you write yourself,
  `promo_validate` names the exact number to declare — copy that. A
  remembered literal is a guess that goes stale.
- **Never measure media yourself.** A placed picture needs its
  `pixelWidth`/`pixelHeight` (a video, `videoNaturalWidth`/`Height`) and a
  take its `duration`. Headless, every open measures what a resource
  leaves out and validate notes it; `promo resource add` (pictures, clips,
  sounds, SVG) writes the measured entry; `promo_media_probe` answers
  several files at once with the `resource` entry each becomes. Do not
  call ffprobe, sips or a script for a number promo already measures. A
  layer that plays its take out says `"durationRule": {"kind":
  "fitContent"}` — no seconds; a line after a line says `"after":
  {"layer": "<prev>", "offset": 0.18}`.
- **Look before you ship.** `promo_render_frames` samples the piece and
  answers with one contact sheet as an image; the authoring tools and
  `promo_validate` attach a glance of the moment they touched. A
  mis-aimed viewport or an invisible caption costs seconds here and
  minutes in a video.
- **Two captions never cross-fade**, and cross-dissolving layers need
  overlap: two clips that end and begin at the same instant both sit at
  zero opacity there and the background flashes through.
- **The file is shared when a person has it open** — see "Two modes"
  above. Headless, it is yours.
- **No 2.5D.** A caption's `tiltX`/`tiltY`, `captionStyle.depth` and the
  device `frame` on a picture are the flat compositor's old tricks: they
  still render, `promo_validate` names them legacy, and new work does
  not use them. A title with a side or a lean is a text body in a stage;
  a device is a device body with the picture on its Screen slot.
- **Colours can be palette names** (`"@accent"`); an undefined name
  renders as the field's default and `promo_inspect` lists it. Name a
  colour that appears more than once.
- **For autocomplete in hand-written files**, point `"$schema"` at
  `docs/promo.schema.json` in this repo.

**Two tool arguments worth knowing:** `promo_render_video` takes
`codec: "prores4444"` (or `"prores422"`) and `alpha: true` for an
edit-ready master with transparency (h264/hevc cannot carry alpha) — a
.mov; `promo_proxy {project}` builds a tier-1 proxy per video resource
once, and every later headless render reads it — do it before working
with long sources. A tool refuses an argument it does not take, naming
the ones it does.

**The features, by the topic word that fetches them.** Each says what it
is for; the schema section says how to write it.

- **Models** (`model`) — a `.glb` in `Resources/`, or a recipe with no
  file at all, shown by a layer of `"kind": "model"`. Camera and light
  are keyframed and ramp: a yaw from −60 to 20 over three seconds is a
  turntable. `materials` paints a slot by the name the file exports, and
  ANY slot can show a picture — an image, a video, or a whole
  COMPOSITION playing in place on the layer's clock — as a screen, or
  wear it as the slot's own colour under the light with `"mode":
  "surface"`. A surface is whatever document you bind to it: a device's
  screen, a cube's face, a label on a vase. Say what a surface IS
  with a `finish` word — `chrome`, `brushed`, `anodized`, `gloss`,
  `satin`, `matte`, `rubber`, `ceramic`, `lacquer`, `paper`, `glass`,
  `frosted` — and the engine owns the physics; `glass` on a `Screen`
  slot is the coat that makes a phone read as a phone. Reach for
  `metallic`/`roughness` numbers only to tune a word. Where a screen
  LANDS is `promo_explain` at that moment: each bound slot's rect on the
  canvas and the share of the frame it covers, measured by rendering —
  never fit a camera law from probe renders.
- **Devices** (`model`) — no file and no tool: a model resource whose
  recipe is `{ "device": { "kind": "phone" } }` (`tablet` lies
  landscape, `tablet-portrait` stands upright for iPad shots, `laptop`) is
  built at load with `Body` and `Screen` slots, and a `Deck` on the
  laptop. The picture goes on `Screen` — an image, a video or a
  composition — and the accent on `Body`. Build a screen's picture to
  its shape: the phone's is 0.46 wide for its height, the tablet's
  1.46, the upright tablet's 0.75 (an iPad screenshot's 3:4), the
  laptop's 1.65. A MAXIMUM CLOSE-UP on a screen — the frame
  covered by the picture, looking straight at it — is one pose per
  body, no measuring: the orbit's `distance` at its floor of 1.05 and
  the field that covers, `"camera": { "yaw": 0, "pitch": 0, "distance":
  1.05, "fov": 50, "target": { "point": [0, 0, 0] } }` for the tablet,
  `"fov": 29.5` for the phone, and for the laptop's leaning lid
  `"pitch": 12, "fov": 28, "target": { "point": [0, -0.05, -0.53] }`,
  on a canvas 1.6 wide for its height. Any other body: look along the
  surface's normal at its centre, distance at the floor, and widen the
  field until a still shows the picture in all four corners.
- **Text as a body** (`recipe`) — real type standing in the scene, lit
  and turning. Reach for it when a title must catch the light or show a
  side; a flat title is a caption.
- **Parts** (`parts`) — anything a product shot needs that is not a
  device or type: a stand, a plinth, a ring, a puck. Box, sphere,
  cylinder, torus, lathe and extrude, assembled like an SVG, each part a
  named slot that takes a colour and a finish word.
- **Stages** (`stage`) — several bodies under ONE camera and ONE light.
  Prefer the one-layer form: a layer of `"kind": "stage"` with `members`,
  the camera and light on its own keyframes. Give it a `floor` word —
  `matte` for a shadow on the table, `glossy` or `mirror` for a polished
  one — and the bodies stand on something; the project's background is
  the table, and a keyed light swings the shadow. The flat form (layers
  sharing a stage name) is read forever and rewritten on open.
- **Languages** (`languages`) — one project, one timeline, in several
  languages. List them with `setLanguages`, read every string with
  `promo_strings`, and write each with `setTranslation` (`key` and `text` from
  a row, `by: "machine"` when you translated it): anything that is a resource's parameter can differ,
  layers and timing cannot. A German screenshot is a patch naming its `filename`
  and pixel size (`promo_media_probe` answers both), a composition of its own is
  `forkComposition`, then `inComposition` with `language`. Japanese, Chinese and Thai have real
  words like any other language. Keep a narration's sentence count and a label's
  length close to the source, and read validate's Languages block after. A
  narration needs its language's own voice (`setTranslation` patch
  `{"speech": {"provider", "voiceID"}}`), then `promo_speak` with `language`,
  `check: true` first: each language is its own spend. Once a language has its
  take, word anchors land on the same word when that sentence says it, else by
  their place in the sentence, and validate lists those; sentence anchors need
  the count kept. `captions` regenerate from its script. Words with no take of
  their own change nothing: the source's sound plays, so its words count.
  `language` on a render picks one, a list or `all`.
- **Routes** (`route`) — the 3D twin of a motion path, for a member's
  move or the camera's flight, with `target` saying where the camera
  looks on the way. A spiral in on the vase: a helix route, one camera
  keyframe carrying that `motionPath`, and `"target": { "member":
  "<vase>" }`.
- **Particles** (`particles`) — confetti, sparks, snow, played by a
  DRAWING layer whose start is the burst's instant. Start from a
  `"preset"` — confetti, sparks, snow, stars, dust, spray, embers,
  bubbles — and write only what differs; a bang is `burst` with no
  rate. Deterministic: the same frame every time, on every host.
- **Paper cards** (`cards`) — a title card, an index card, a tag: a
  caption with `plate` (indexCard, tag, tape), two-colour `runs`,
  `fitWidth` and a `rotation` of −2.5 — no picture drawn for it.
- **On the art** (`place`) — a sticker, a doodle or a burst that must
  stay on a face or a hand while the scene pushes in: its placement
  `"on": "<scene layer>", "at": [x, y]` (0–1 of the scene's picture).
  Stickers come built in: `promo sticker list`, then `sticker` on
  promo_upsert_layer (`"heart accent=B0522F"`).
- **Morph** (`morph`) — a body bursting into a word. Particles in a
  stage with `morph: { from, to }`, ramped by `progress` 0 → 1 on a
  drawing member; the first body dissolves as they leave and the second
  assembles as they land. For an explosion: 0 → 0.45 in ~0.7 s
  (`easeOut`), → 0.6 over ~1 s, → 1 in ~1.5 s, the last two keyframes
  `"easing": "smooth"` so the points never stop between.
- **Environment** (`environment`) — what chrome and gloss mirror. A
  metal with nothing to reflect reads as flat grey. A preset (studio,
  sunset, night) or a PICTURE of the world: `{ "resourceID": "<uuid>" }`
  naming an image in the project, a panorama twice as wide as tall, for
  a room the bodies really stand in.
- **Kinetic reveals** (`reveal`) — a caption arriving a piece at a time.
  By word with `"seconds": 1.2` is the kinetic-type look; by character
  is busier and wants short text.
- **Designed type** (`tracking`) — a caption's `tracking`, `weight` and
  `lineHeight`. The numbers that work are under "Design guidance" below.
- **A rect** (`rect`) — a drawing shape with an optional `cornerRadius`:
  the accent bar under a headline, the plate behind it, the rounded
  window a screenshot sits in, or a mask.
- **Animated drawings** (`builds`) — a diagram, a chart, a whiteboard
  sketch that BUILDS: the drawing's shapes arrive and leave in `steps`,
  each with a transition — `draw` strokes a line on as if by pen, and
  `fade`, `wipe`, `scale`, `slide` work too — at named `anchors`. It is
  still one drawing resource on a drawing layer, and at rest it is the
  still drawing. The drawing gives every anchor a default time; a layer
  re-times them in its own seconds (`"anchors": {"curve": 2.5}`), so the
  curve lands on the narrator's word without touching the drawing, and
  two layers can play one build to different timings.
  `"durationRule": {"kind": "fitContent"}` makes the layer last the
  build. `promo_explain` at a time names the step in force. Reach for a
  build before stacking one layer per shape.
- **Masks** (`mask`) — `maskResourceID` on a video or image layer. A
  drawing or an SVG is a WINDOW: the layer shows through its ink, and
  the mask fields fly the window over still footage. A VIDEO is a
  MATTE: a black-and-white clip of the content's own frame, white where
  the content stays (a person cut out of a camera recording), read at
  the content's source time and through its crop, so trims, speed and
  viewports carry it. It must have the content's shape (half size is
  plenty). Headless has no person finder, so bring the matte: a
  background-removal tool's output, or ffmpeg drawing the shape.
  `maskInverted` flips either kind. The PromoShot apps make the matte
  themselves for a video comment's Cutout shape.
- **SVG** (`vectors`) — a logo, an icon or an illustration as the file
  itself: `promo_upsert_layer {"kind": "image", "file": "logo.svg"}` (or
  `promo resource add`) keeps it a `vector` the core draws sharp at any
  size, its text as outlines; it can be a mask. Never redraw an SVG as
  drawing shapes. To recolour, hide, move or re-word one of its parts,
  read its elements in promo_inspect (each has a tier and the reason
  for it) and use `promo_apply` with `setVectorOverride`
  (`resetVectorOverride` undoes it); the file itself never changes. To
  animate a part on a layer (a badge pops in, a wordmark shifts colour),
  key it with `setVectorNodeKey` — quick eased moves with holds; draw an
  outline on with `trimEnd` 0 → 1, and give a part `"fill": "@accent"`
  to follow the theme. To
  edit plain parts' points (tier C), `makeEditableShapes` moves them into
  a drawing on a layer just above, the picture unchanged — or refuses
  with the reason (a gradient, a miter join…) and the part stays SVG.
- **Transitions** (`transition`) — ten kinds, on a layer's own edges or
  at a swap between two resources.
- **Image effects** (`effects`) — blur, glow, vignette, grain, sharpen,
  per layer and keyframable.
- **Chroma key** (`chroma`) — key a green screen on a video or image
  layer, tolerance and softness per layer.
- **Audio effects** (`audio`) — normalize, compress, EQ on a resource.
- **Ducking** (`audioFocus`) — `"audioFocus": true` on the voice (or a
  clip whose own sound should come through) lowers every other sound
  while it plays: −14 dB over 0.1 s by default, `"duckDb"` and
  `"duckRamp"` on the same layer to set it. Under narration, −9 dB with
  a 0.4 s ramp keeps a music bed audible.
- **Markers and chapters** (`markers`) — named times that become the
  mp4's chapter list.
- **A look from a `.cube`** (`lut`) — a LUT resource, applied per layer
  with an amount.
- **Compositions** (`composition`) — a whole document inside the
  project: a resource of `"kind": "composition"` with its own canvas
  and `layers`. Place it by a layer like any picture — build a card
  once and place it three times; editing it changes all three — or
  bind it to any surface's slot, where it plays in place on the
  layer's clock: a reel on a screen, an app flow, a film on a wall, the
  next scene of the piece on a device. The composition never knows it
  is a texture: build it as its own film, as long as the whole piece,
  with a camera of its own, to the shape of the surface that will show
  it. THROUGH THE SURFACES, three or four levels deep, is then one
  feature used over and over — switching which composition is MAIN: ONE
  video layer from frame one, a swap keyframe (`resourceID`) at each
  switch naming the next film with a `transition` (a fade, a wipe), no
  `sourceTime` so the film arrives where its clock already is — the
  same instant the screen was showing — and the outer camera flying to
  the maximum close-up on its screen (above) just before. A film that
  should start fresh at its takeover says `"sourceTime": 0`; one that
  should hold still until then says `"playback": "pause"` on its first
  keyframe and `"play"` at the switch. `"placement": { "mode": "fill" }`
  is a centred cover crop and a close-up covers by width, centred, so
  the bands nest on their own; nothing is measured between the films. A
  CAROUSEL of films on a flat canvas is the same feature without the
  close-up: one video layer holding a card's rectangle (`placement`:
  height, anchor, offset), a swap keyframe per card naming the next
  composition with its own `transition` — push, wipe, blurDissolve,
  zoom, flash, glitch, dip — and `"sourceTime": 0` so each film starts
  as it arrives; a caption layer above swaps its words on the same
  instants. Every film is built to the card's shape and knows nothing
  of the others. Keep
  the studio's key box out of a leaning lid's mirror
  (`"environment": { "rotation": 180 }`) and bring the key light away
  from the screen before the switch: the glass, and its glance, go
  with the fade.
- **Follow the pointer** (`pointer`) — a Mac recording carries the
  cursor track, and `follow` on the layer keeps the viewport on it.
- **Auto zoom** (`pointer`) — on a screen recording, `promo_apply` with
  `{"kind": "autoZoom", "layerID": "screen"}` (`amount` subtle | normal |
  strong, `pace` calm | normal | brisk, `skip` a list of `[start, end]`
  recording seconds to leave wide, `activity` a measured activity track
  to store on the recording in the same step) eases in on each click,
  pause of the pointer or measured burst of activity, holds, and eases
  out or pans on. It writes ordinary viewport keyframes tagged `auto` — retime or
  delete them like any other; a re-plan replaces only the untouched ones,
  and never zooms past the recording's own pixels. It turns `follow` off
  (follow would override it); `"remove": true` takes it all back off.

## Design guidance for store work

One short headline per shot, above the device; same background and
typography across the set; the headline must describe what the picture
shows. Type carries the set: an eyebrow line in small tracked-out caps
(+6), the headline heavy and slightly tightened (−1.4) at a 1.05 line
height, a medium subtitle under it, and a short `rect` accent bar
between the words and the device. A glow round the device is its
frame's own shadow in the accent colour — `shadowColorHex` the accent,
`shadowOpacity` about 0.34, `shadowRadius` wide (~54 at 1080) — with
`borderColorHex` the same accent at a `borderWidth` of a few px.
Prefer a canvas the source drops into at native size. A set of
stills is a slideshow with hard cuts — every frame is then a finished
screenshot, and the same project doubles as a promo reel.

Pace a MOVING piece like a presentation, not a drift: one eased ramp
across a whole clip reads slow. Move a stage camera in two or three
quick eased-OUT moves of 0.8–1.3 s with holds of about 2 s between (a
hold is a keyframe repeating the values, reached by a long linear ramp),
let the key light fly AHEAD of the camera on every move and drift a
little during the holds, reveal a caption in a second or less, and cut
between beats rather than cross-fading. A move that passes THROUGH
three or more keyframes takes `"easing": "smooth"` on every one of
them: per-ramp easing (easeIn/easeOut/easeInOut) stops at each
keyframe and the piece hitches there; smooth is a cubic through the
neighbouring keyframes that keeps the speed, never leaving their two
values, and holding when they are equal. It shapes keyframed NUMBERS;
a gradient, a transition or a reveal still ramps linearly under it, and
on a motion path it means even speed along the curve. Ease only the two
ends. A sticker or card that POPS in is two keyframes, not four: zoom 0
then zoom 1 with `"easing": "easeOutBack"` over 0.25–0.4 s (`overshoot`
0.1–0.2 of the move; "easeOutElastic" for a spring, "easeOutBounce" for
a drop). A body that TURNS is the
exception: spin it in one continuous linear turn (a camera or a member
yaw of 0 → 360 over the shot) under a light that stays put, so each
side passes the light; do not chop a spin into moves.

A leading or trailing caption still needs room: `promo_validate` lays
every caption out for real and names one that runs past the canvas, one
that sits within a safe band of the LEFT or RIGHT edge, 5% of the
canvas's shorter side ("sits 12 px from the canvas's left edge (safe ≥
54 px)"), and one substantially overlapped
by a picture, body or stage that draws above it. Sitting close to the
BOTTOM is not flagged: that is where a lower third belongs. The same
lines ride the replies of `promo_upsert_layer` and `promo_apply`, so
fix them in the same turn — with margins, a placement offset, a smaller
size or a higher sortIndex, never by centring everything.

## With the app attached

The Mac app runs the same tool contract from Settings → Automation, plus
what only an app can do:

- `promo_open` puts the project in front of the person — and from then
  on the file is SHARED, not surrendered. Edits you write land in their
  open editor: additions always; the person's unsaved work wins any
  conflict. `promo_upsert_layer` through the app is the best write
  while they watch — it arrives as ONE step in their own undo history,
  so the person can ⌘Z you. Re-inspect at their turns (`updated:`
  changes when anyone saves) and re-anchor on the ids it lists.
- `promo_context` is the person's gaze: which projects are open (and
  unsaved), the selected layer by the id the FILE spells, the playhead,
  the open section, their standing note to you, and whether Ask before
  applying is on. Read it before "make this one bigger".
- The app pushes the person's turn: open a server→client stream (GET
  /mcp, Accept: text/event-stream) and the open project is a resource
  (`resources/list`); `notifications/resources/updated` arrives when
  they save — the turn signal without polling.
- Ask before applying: when it is on, a write on the open project answers
  "proposed" and waits in the Agent panel until the person applies or
  discards it — do not retry; read `promo_context` and continue.
- `promo_speak` there uses the provider key in the person's Keychain, so
  no environment variable is needed.
- Access is per-folder: a tool answering `access_required: <path>` means
  the person approves that folder in PromoShot once, then retry. The
  app's `promo_workspace` names a pre-approved folder.
- Free-tier renders through the app carry the PromoShot watermark,
  exactly as in the app.
