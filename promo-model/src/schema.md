A PromoShot project is a FOLDER:

  <project>/metadata.json     the composition
  <project>/Resources/        the media — this IS the inventory

A file in Resources/ does not have to be declared to be used. Its id
is uuid5(uuid5(NAMESPACE_URL, "promoshot.resources/" + <project id>),
<filename>), uppercase: compute it, point a layer's resourceID at it,
render. The "resources" array is for editing STATE (trims, cuts,
speed, volume, caption text, a speech spec) — declare an entry only
for what you customize. A declared entry whose file is gone is
reported missing rather than rendering as nothing.

metadata.json (only the fields that matter for authoring):

{
  "id": "<uuid>", "name": "...", "createdAt": 0, "state": "recorded",
  "minReaderVersion": 34, "trimStart": 0, "trimEnd": 0,
  "videoDuration": 0, "subtitles": [],
  "compositionSettings": {
    "canvasWidth": 1920, "canvasHeight": 1080, "fps": 60,
    "backgroundColorHex": "0E1726",
    "backgroundGradient": {
      "kind": "linear|radial", "start": [0, 0], "end": [1, 1],
      "repeat": "clamp|repeat|mirror",
      "stops": [ { "colorHex": "0B1026", "at": 0 },
                 { "colorHex": "1B4A8B", "at": 1 } ] },
    "videoCornerRadius": 14, "videoBorderWidth": 1,
    "videoBorderColorHex": "26364F",
    "videoShadowColorHex": "000000", "videoShadowOpacity": 0.35,
    "videoShadowRadius": 24, "videoShadowOffset": [0, 12],
    "subtitleFontFamily": "system", "subtitleFontSize": 54,
    "subtitleBold": true,
    "subtitleColorHex": "FFFFFF", "subtitleBackgroundOpacity": 0.0,
    "subtitleLeftMargin": 90, "subtitleRightMargin": 90,
    "subtitleVerticalMargin": 950
  },
  "resources": [
    { "id": "<uuid>", "kind": "video|image|audio", "filename": "clip.mp4",
      "displayName": "...", "addedAt": 0, "duration": 6.5,
      "trimStart": 0.15, "trimEnd": 6.35, "looped": false,
      "imageCuts": [], "disabledAudioTrackIndices": [],
      "mediaCuts": [
        { "id": "<uuid>", "name": "The formula bit",
          "trimStart": 12.0, "trimEnd": 18.0 }
      ] },
    { "id": "<uuid>", "kind": "path", "filename": "",
      "displayName": "Swoop", "addedAt": 0,
      "imageCuts": [], "disabledAudioTrackIndices": [],
      "path": { "start": [0, 0], "end": [100, 0],
                "controls": [[50, -60]] } },
    { "id": "<uuid>", "kind": "composition", "filename": "",
      "displayName": "Title card", "addedAt": 0, "duration": 4,
      "pixelWidth": 1920, "pixelHeight": 1080,
      "imageCuts": [], "disabledAudioTrackIndices": [],
      "composition": { "canvasWidth": 1920, "canvasHeight": 1080,
                       "backgroundColorHex": "0E1726",
                       "layers": [ "...ordinary layers, referencing THIS project's resources by id..." ] } },
    { "id": "<uuid>", "kind": "image", "filename": "walk.png",
      "displayName": "Walk", "addedAt": 0,
      "imageCuts": [], "disabledAudioTrackIndices": [],
      "sampling": "nearest",
      "sprite": { "columns": 4, "rows": 2, "frameCount": 7,
                  "fps": 12 } }
  ],
  "layers": [
    { "id": "<uuid>", "name": "Background", "sortIndex": 0,
      "kind": "background", "isEnabled": true, "startTime": 0,
      "keyframes": [] },
    { "id": "<uuid>", "name": "Clip", "sortIndex": 1, "kind": "video",
      "isEnabled": true, "startTime": 0, "duration": 4.5,
      "resourceID": "<the resource's uuid>", "keyframes": [ ... ] },
    { "id": "<uuid>", "name": "Headline", "sortIndex": 2, "kind": "caption",
      "isEnabled": true, "startTime": 0.45, "duration": 3.6,
      "fadeIn": 0.28, "fadeOut": 0.4,
      "captionText": "A fast spreadsheet for Mac",
      "captionStyle": { "alignment": "center" }, "keyframes": [ ... ] }
  ]
}

The format is ONE version, and `minReaderVersion` says which readers may
open a file for writing. Do not guess it: the tools stamp it from the
fields a file uses whenever they write, and for a file written by hand
promo_validate names the exact number to declare.

Ids are strings, unique within the file — that is the whole rule every
reader asks. UUIDs are what the apps mint for new entities; a headless
author may use short mnemonic ids instead ("bg", "clip", "k0") and the
CLI, the MCP servers, the renderers and the apps take them as-is and
keep them. Keep ids UNIQUE: two records sharing a spelling are one id to
every reader, and promo_validate names exactly that.

Layer kinds: background, video, image, drawing, caption, audio, and —
in the features below — model and stage. sortIndex is z-order, low to
high.

The rest is in sections headed by the words each answers to, and
`promo_schema_full {"topics": [...]}` takes any of them: keyframes,
placement, timing, beats, beat effects, transitions, swaps, motion, viewport,
captions, type,
reveal, backgrounds, palette, frames, look, masks, drawings, vectors, nodes, media,
midi, and
each feature by its own word.

## Keyframes — keyframe, easing, ramp, hold, transitionDuration, transitionPercent, tracks

A keyframe animates a layer over its LOCAL time:

  { "id": "<uuid>", "time": 0.45, "zoom": 0.76,
    "horizontalShift": 240, "verticalShift": 150,
    "rotation": 0, "opacity": 1.0, "transitionDuration": 0.45,
    "transitionPercent": 100,
    "viewport": [0.25, 0.25, 0.5, 0.5], "easing": "easeInOut",
    "placement": { "height": 620, "anchor": "center", "offset": [0, -40] },
    "motionPath": { "pathResourceID": "<a path resource's uuid>",
                    "flipped": false, "startAt": 0, "endAt": 1 } }

- transitionDuration is the ramp INTO this keyframe's value; the value
  holds until that ramp begins. Two keyframes with a transition make a
  fade or a move; one keyframe is a constant.
- `easing` shapes the ramp INTO this keyframe: "linear" (the
  default, and what every ramp was before this existed), "easeIn"
  (slow start), "easeOut" (slow arrival), "easeInOut" (smoothstep,
  the workhorse for a move that starts and stops) or "smooth" — a
  cubic through the neighbouring keyframes' values in time, so a
  value that passes THROUGH several keyframes keeps its speed at each
  one instead of stopping there, which per-ramp easing always does.
  Use smooth on every keyframe of a move with more than two. It never
  leaves the two keyframes' own values, and two keyframes with the same
  value HOLD. It shapes the VALUE, not the clock, so it applies to the
  keyframed numbers — zoom, position, a stage member's place, and any
  other scalar — while a gradient, a transition and a caption reveal
  ramp linearly under it, and along a motion path it means even speed
  down the curve. A project using it carries `minReaderVersion: 41`,
  because a reader that does not know it writes "linear" back on save.
  Every other unknown value falls back to linear rather than failing
  the file.
- The overshoot curves are for a POP — a sticker or card arriving with
  life, in two keyframes instead of four: `{"time": t, "zoom": 0}` then
  `{"time": t + 0.3, "zoom": 1, "transitionDuration": 0.3,
  "easing": "easeOutBack"}`. "easeOutBack" arrives past the target and
  settles; `"overshoot": 0.1` beside it is how far past, as a share of
  the move (0.1 when absent, 0 for none, at most 1 — 0.2 on a zoom of
  0 → 1 peaks at 1.2). "easeInBack" pulls back by `overshoot` first,
  "easeInOutBack" does both and passes each end by it. "easeOutElastic"
  springs past by about a third and rings down inside the ramp;
  "easeOutBounce" drops onto the target and bounces, never past it.
  The swing is the VALUE's: zoom, position, rotation, tilt, depth and a
  viewport travel past their keyframes; what has a range clamps after
  the curve — opacity and the grade stay in theirs, a colour never
  leaves its two ends, a morph stays 0…1, a viewport stays inside the
  source. On a transition, a caption reveal or a motion path's
  progress the curve is clamped to its ends — it arrives early and
  holds instead of swinging.
- `easing` applies to whatever the
  keyframe carries — zoom, position, viewport, rotation, opacity,
  gradient — and to the SPEED along a motion path, so an eased move
  travels its curve on the clock it grows on. Because each track
  ramps on its own keyframe, one property can ease while another
  does not. Reach for easeInOut on anything that starts and stops:
  a linear zoom or pan reads as mechanical, and this is the single
  cheapest thing that makes a move look intentional.
- Keyframes are PER-TYPE TRACKS: a keyframe speaks only for the
  fields it carries, and each property interpolates over the
  keyframes that define it, each ramp using its own keyframe's
  transition. Zoom keyed at 0/60/120 coexists with movement keyed at
  0/0.5/1.5 on one layer. Two keyframes may share a time, one per
  type — a zoom that ramps through only the last 1s of a 30s move is
  two keyframes at t=30: one carrying the shifts with
  transitionPercent 100, one carrying zoom with transitionDuration 1.
  The two shifts are ONE track (a position is a point, and a motion
  path moves it as one); zoom, rotation, opacity, tilt, viewport,
  gradient, gain, shutter and the grade scalars are each their own.
  Within one track, two
  keyframes at the same time resolve by ARRAY ORDER — the later
  wins from that instant on, the same rule layer order plays for z.
- transitionPercent is the same ramp as a share of the gap from the
  previous keyframe: 100 starts moving immediately and arrives exactly
  on time, 0 holds still and is simply at the new value when the
  keyframe lands. It wins when both are present, and unlike a duration
  in seconds it still means what it meant after the layer is
  stretched or its material replaced.

## Placement — place, anchor, offset, position, layout, height, width

- `placement` is the drawn box as a RULE instead of numbers, and it
  is the tool to reach for FIRST when sizing or positioning an image
  or video layer: one of `height`/`width` (drawn size in canvas px)
  or `mode` ("fit" contains the canvas, "fill" covers it), plus
  `anchor` (topLeft, top, topRight, left, center, right, bottomLeft,
  bottom, bottomRight — default center) and `offset` ([x, y] px from
  the anchor). It replaces the zoom/shift arithmetic entirely — no
  more `zoom = height/canvasHeight` or centering maths that needs
  the source's pixel size. The rule is stored and re-resolves at
  every read, so it survives swapping the media for another aspect.
  It wins over raw zoom/shifts on the same keyframe; a rule with no
  size is position-only and keeps the keyframe's own zoom. Rules
  ramp like everything else: two placement keyframes blend their
  resolved numbers on the ordinary transition clock, easing and
  motion paths included. Width and anchoring need the source's
  aspect, which comes from the resource's stored `pixelWidth`/
  `pixelHeight` (images; app imports stamp them — include them when
  authoring by hand) or `videoNaturalWidth`/`videoNaturalHeight`
  (videos); a sprite resolves against one cell. A `frame` of kind
  "device" resolves against the SLAB, not the picture inside it: the
  device is baked around the image before anything lays the layer
  out, so it is wider than its screenshot and a different shape, and
  the rule sizes and centres the thing that actually lands on the
  canvas. A "border" frame does not change the size a rule resolves
  against. Without a stored size the rule assumes a square source
  and promo_validate says so. Image and video layers.
- On the art: `"on": "<scene layer id>", "at": [x, y]` (0–1 across the
  scene's whole picture) keeps the box's anchor point on that point of
  the scene as its viewport pans and zooms, through the ramp; `offset`
  nudges in canvas pixels, the box keeps its size. Images, drawings and
  particles (a field by its emitter). `at` ramps between keyframes on
  the same scene. A sticker on a face stays on the face.
- Layer placement: a media layer's rect has its TOP-LEFT at
  (horizontalShift, verticalShift) in canvas coordinates, and is scaled
  by (canvasHeight / sourceHeight) * zoom. So zoom = scale *
  sourceHeight / canvasHeight.

## Timing — time, timeline, wait, waits, durationRule, duration, startTime

Times can also be musical (`{"beats": 4}`, topic `beats`) or name a
narration's words (`{"word": 12, "of": "intro"}`, topic `speech`).

- `timing` puts a layer on the timeline as a RULE instead of numbers:
  its start and end anchor to a NEIGHBOUR in the stack, plus an
  offset in seconds. { "timing": { "start": { "from":
  "previousStart", "offset": 0.45 }, "end": { "from": "previousEnd",
  "offset": 0 } } } on a caption is "enter half a beat after my
  clip, leave with it", and it stays true when the clip is
  retrimmed. `from` is previousStart / previousEnd (the neighbour
  one sortIndex step DOWN — the caption's clip) or nextStart /
  nextEnd (one step up); `offset` defaults to 0 and may be negative.
  The PEER forms — previousPeerStart / previousPeerEnd /
  nextPeerStart / nextPeerEnd — walk past layers of OTHER kinds to
  the nearest layer of the SAME kind, which is what lets a slide
  chain to the previous slide across the narration between them: no
  slide's start ever depends on how long a sound turned out to be.
  Half a spec is fine: no `start` keeps the layer's own startTime,
  no `end` keeps its own duration, so a start anchor alone slides
  the layer whole. Anchors reach exactly ONE layer either way, so
  chained layers are always a contiguous run — a slideshow is each
  clip's start anchored to previousEnd, and inserting a clip
  re-times everything after it. startTime stays REQUIRED on the
  wire: every open (app, CLI, render) resolves the spec and
  OVERWRITES startTime/duration with the answer, so on an anchored
  layer the stored numbers are only a cache — write 0 and let
  resolution fill them in. An `end` anchored to a layer that never
  ends (a background with no duration) means "run to the end of the
  composition". Resolution never refuses: what cannot be honoured
  is named by promo_validate and the layer keeps its stored
  numbers — an anchor with no neighbour on that side, a START
  anchored to the end of an open-ended layer (it would begin as the
  composition finishes), two neighbours each waiting on the other,
  and offsets that put the end at or before the start, which clamp
  to zero length and render NO frames, not one. In the app the
  attachment holds until the person drags the layer to numbers of
  their own; then their edit stands and the attachment is dropped,
  rather than snapping back on the next open.
- A keyframe may `wait`, and a layer states what frees one. `"wait":
  true` holds a keyframe until one of its LAYER's `releases` fires:
  `"releases": [{ "layerId": "<a layer>", "on": "start" | "end" }]`,
  where `on` defaults to "end". The keyframe names nothing — the list
  is a POOL, and any release in it frees the next keyframe still
  waiting, so a narration can be reordered or deleted without touching
  a keyframe. Resolved like `durationRule`: stored, re-resolved on
  every open, with the answer written back into `time` — which is why
  it needs no reader version, since a reader that knows nothing of
  waiting sees a plain number and draws the last good answer. A wait
  only ever pushes a keyframe LATER: a release already behind it is
  spent, not owed, and when nothing is left the wait is SKIPPED and
  the keyframe keeps its time. That is what makes resolution one
  forward pass with no deadlock. A wait whose layer names no release
  that can fire — an empty list, or one pointing at a layer that is
  gone or never ends — is reported by `promo_validate`; a release that
  has merely already fired is the ordinary case and says nothing.
  Times are the LAYER's own seconds, so a release is measured from
  where that layer starts.
- `durationRule` derives a layer's DURATION by rule — the time-twin
  of `placement`: stored, never baked, re-resolved on every open,
  with startTime/duration remaining the resolved answer every
  renderer reads. { "durationRule": { "kind": "fitContent" } } on an
  audio or video layer plays its RESOURCE out, however long the file
  turns out to be — the part it plays (its media cut, the trim) at its
  speed (a speech draft with no file yet keeps its stored duration). { "durationRule": { "kind": "fitDependents",
  "tail": 2.5 } } holds the layer AT LEAST its stored duration,
  extended so every layer whose start is anchored to it (its
  DEPENDENTS — containment via previousStart / nextStart, never the
  sequencing or peer forms) finishes inside it, plus `tail` seconds
  of air. That is "the slide stays N seconds or waits for its
  narration" as a rule instead of an app policy: synthesize a longer
  take, and the next resolve re-times the whole show — headless
  included. A rule and an `end` anchor on the same layer are two
  producers for one number; the anchor wins and promo_validate says
  so, as it also names a fitContent with no resource and a
  fitDependents nothing is anchored to.

## Beats — beats, bars, beat, bar, snap, beatClock, beatGrid, bpm, tempo, music, sequence, after

Words instead of beats: topic `speech`.

Times can be musical. These fields take an object in place of seconds:
a layer's `startTime`, `duration`, `fadeIn`, `fadeOut` and the
`duration` of its `transitionIn`/`transitionOut`, and a keyframe's `time`
and `transitionDuration`.

- Lengths: `{"beats": 4}`, `{"bars": 2}` — fractions are fine
  (`{"beats": 0.5}`), never below 0.
- Positions on the grid, 1-based: `{"beat": 17}`, `{"bar": 5}`; beat 1 is
  the first downbeat, and `{"beat": 0}` is the pickup before it.
- `{"snap": "beat", "near": 12.3}` — the grid point nearest 12.3 s
  (`"downbeat"` and `"bar"` both mean bar starts); a tie goes earlier.

Exactly one key (`snap` with `near`); anything else is refused with its
path. Seconds stay the default, and one project may mix both.

Where each lands:
- `startTime`: a position is the point; a length counts from beat 1, so
  `{"beats": 4}` starts where `{"beat": 5}` does.
- `duration`: a length counts along the grid from the layer's start; a
  position is where the layer ENDS (`{"bar": 9}` = "until bar 9").
- `fadeIn`, `transitionIn.duration`: a length forward from the start;
  `fadeOut`, `transitionOut.duration`: back from the end. Lengths only —
  a position there breaks, and the stored seconds stand.
- A keyframe's `time`: a length counts from the layer's start, a position
  is that point on the grid (both become layer-local seconds);
  `transitionDuration` is a length back from the keyframe.

Whose beats: `compositionSettings.beatClock` —
`{ "resourceID": "<audio>", "startTime": 0 }`, the audio resource whose
grid counts and the output time of its second 0. Without `startTime`, the
clock follows the first enabled audio layer that plays the resource,
through its trim and speed. A composition resource's own
`composition.beatClock` is its clock — a nested composition never counts
its parent's — and a layer's own `beatClock` overrides for that layer.

The grid: `beatGrid` on the audio resource —
`{ "bpm": 128, "offset": 0.469, "timeSignature": [4, 4] }`: the tempo, the
first downbeat in the audio's own seconds (0 when absent), and beats per
bar first. Beat k (0 is beat 1) sits at
`clock + (offset + k × 60/bpm) / speed` — plain arithmetic, the same
seconds on every machine. No `beatGrid`, and promo measures the song when
it opens the project: tempo, beats and downbeats, cached by content in
`Resources/.beats/` and the answer from then on — so swapping the song's
file re-times the whole edit. The apps share that cache. `promo beats
<song>` (promo_beats) shows the analysis: its beats — one steady grid, or
the tracked beats of a tempo that moves; cuts land on exactly those — its
sections (loudness, bass, brightness, busyness, timbre) and a confidence.
Under 0.6 is a guess to check by ear. `--bpm-hint` (kept on the song as
`bpmHint`; `--clear-hint`) keeps the tempo near a number, its half or
double; `--refresh` measures again. A stated `beatGrid` sets tempo and
offset only — sections stay measured; validate names a hand tempo's drift.

Back to back, without computing a start: `compositionSettings.sequence`
(or a composition's own `sequence`) is a list —
`[{"layer": "s1", "beats": 4}, {"layer": "s2", "bars": 1},
{"layer": "s3", "seconds": 2}, {"layer": "s4", "duration": {"beats": 2}},
{"layer": "s5"}]` — each layer starting where the one before ends and
lasting its entry's length (none keeps its own `duration`). The first
layer's own `startTime` opens the sequence (`{"beat": 1}` for the first
downbeat; a number snaps to the nearest beat, never before 0 s). With a beat clock, every cut
lands on the grid: a start in seconds snaps to the nearest beat, and so
does a `seconds` length's end. A layer's `after`: `"s1"` starts it where
layer s1 ends, `{"layer": "s1", "offset": 0.5}` (or `{"beats": 1}`) a
little later — by id, anywhere in the stack, and chains follow through.
Ids are the same composition's. A layer in the sequence that also has
`after` or `timing.start`, a layer listed twice, an unknown id, and a
circle of `after` are breaks — the sequence wins, then `after`, and a
circle keeps its stored starts. Move a sequenced layer by hand and it
leaves the sequence; change only its length and its entry becomes that
many seconds; move an `after` layer and its `after` goes.

Without a clock, musical values resolve against 120 BPM with beat 1 at
0 s, and promo_validate names every one. A clock whose song cannot be
measured (no file, or a compressed one and no ffmpeg) lays out the same
way, validate names it as a break, and a render waits for a grid. Every
tool writes the resolved seconds where the renderers read them and keeps
the musical value in the file; set a field to seconds and that one value
is plain seconds from then on. The apps' editors snap a layer's start or
end to a beat or bar, writing `{"beat": n}` or `{"bar": n}`.

## Speech — word, words, sentence, speechClock, during, voiceover, narration timing, cut on words

Times can name a word of a take — a narration, or a recording with a
`transcript`. The fields that take a musical position take one:
a layer's `startTime` and `duration`, and a keyframe's `time`.

- `{"word": 12, "of": "intro"}` — word 12 (1-based) of take `intro`;
  `{"word": "Euclid", "of": "intro"}` the first word that says it (case and
  outer punctuation ignored), `"nth": 2` the second. Words are the
  script's: when a timing voiced one in several tokens (an import's
  `twenty` + `five` for "twenty-five"), the word keeps them as `pieces`,
  and `{"word": "twenty"}` (or a `during` on it) lands on the piece.
- `{"sentence": 2, "of": "intro"}` — sentence 2.
- `{"snap": "gap", "near": 4.2, "of": "intro"}` — the gap between words
  nearest 4.2 s (the safe place to cut); also `"word"`, `"wordEnd"`,
  `"sentence"`.
- `"edge": "start"` or `"end"` picks the word's (or sentence's) edge;
  `"offset": -0.1` (seconds) or `{"beats": -0.5}` moves it; `"quantize":
  "beat"` (`"downbeat"`, `"bar"`) then lands it on the beat clock's grid.
- `{"word": 12, "text": "Euclid"}` guards the index: when the line is
  rewritten and word 12 is no longer "Euclid", the time follows "Euclid"
  and validate says so.
- `"play": 2` — on a layer that loops its take (`beyondEnd: "loop"`)
  each word is said once per play; this picks the second. Without it a
  keyframe lands in the play its layer shows, anything else in the play
  nearest where it stands (the first, for a new value), and validate
  warns that the take is said more than once.

A speech value is a position: in `startTime` the layer starts there, in
`duration` it ENDS there (`{"sentence": 2, "of": "intro"}` = "until
sentence 2 ends"; the default edge there is the end), in a keyframe's
`time` it is that moment, made layer-local. `fadeIn`, `fadeOut`,
`transition*.duration`, `transitionDuration` and `after.offset` need a
length — a speech value there breaks, and the stored seconds stand.

`of` is a resource id (the first enabled audio or video layer that plays
it counts), or the id of a layer that plays it. Leave it out under a
speech clock: `"speechClock": {"layer": "vo"}`, or `{"resourceID":
"intro", "startTime": 0}` for a take no layer plays — on
`compositionSettings`, on a composition (its own scope) or on a layer.
With neither and exactly one take playing, that one counts (with a
warning). The words follow the layer: its start, trim, speed and media
cut; a word the layer never plays breaks.

`during` places a layer on a span: `{"sentence": 2, "of": "intro",
"lead": 0.15, "hold": 0.25}` (or `"word": 5`, or `"words": [3, 9]`) sets
`startTime` and `duration` together — from the span's start − lead to its
end + hold; a negative lead or hold insets it. A layer in the sequence that also says `during` breaks (the
sequence places it); `during` beside `after` or `timing.start` breaks too
(`during` places it). Move or resize a `during` layer by hand and
`during` goes; the numbers stand.

Where the word times come from: the provider's own timing when the take
was voiced (ElevenLabs, Google, the local voices), else promo aligns the
take to its text on open and keeps the answer in `Resources/.words/`,
keyed by the audio and the text — `promo words` (promo_words) shows it.
A take with no timing yet lays out on an estimate, validate says so, and
a render waits for it. A MEASURED timing under 0.6 confidence (an alignment or
a transcription unsure of itself — a song over its music) places nothing
on its words, because wrong is worse than plain: a synced reveal or
karaoke shows its caption whole with no word lit, `captions` makes none,
and a time, `during` or word trigger keeps the seconds the file stores.
validate warns for each; a surer timing (the provider's, an import, a
transcription) lifts it. Rewrite a line and re-voice it, and every cut on
its words moves with them. validate lists "Speech times": each value, the
word it landed on, and the timing's source. A recording's script is its
`transcript` (a narration's is `speech.text`); a word the timing got
wrong is fixed by hand with `speech.wordFixes`: `[{"word": 7, "start":
3.42, "end": 3.80}]` in the take's own seconds, over whatever record it
has. A recording voiced elsewhere that came with its word timings —
edge-tts's `WordBoundary` events (`offset`/`duration` in 100-ns ticks +
`text`), or `[{"text", "start", "end"}]` in seconds — hands them over with
`promo words <project> --resource vo --import timings.json` (promo_words
`import`; `--provider` names the voice, edge-tts is recognised): matched
onto the transcript and kept as the provider's timing, which no realign
replaces until the take changes.

## Speech cuts — sync, captions, karaoke, emphasised, per, until, slides per sentence, generators on words

A caption reveal arrives on the words: `"reveal": {"by": "word", "mode":
"highlight", "highlightColorHex": "@accent", "sync": {"of": "intro"}}` in
a caption's `captionStyle` (the layer's, or its caption resource's), or
in `compositionSettings.subtitleReveal` for every caption that has none of
its own — in a composition too, where the take is one its layers play. The
caption's words are matched to the take's — the caption may be one
sentence of a longer narration — and each arrives when it is said; a
highlight lights the word while it sounds and goes out between words.
`"sync": {"of": "intro", "words": [5, 12]}` (or `"sentence": 2`) pins the
span. A word the take does not say arrives between its neighbours, and
validate says how many matched. With `by: "character"`, the letters of a
word type across the time it is said; with `"line"`, a line arrives with
its first word and stays lit until its last word ends.

Captions from a narration: `"captions": {"by": "sentence", "maxWords": 8,
"maxSeconds": 3.5, "lead": 0.1, "hold": 0.25, "reveal": {…}, "style":
{…captionStyle…}}` on the audio or video layer that plays the take makes
one caption layer per sentence (`"by": "phrase"`: per comma, too), split at
the comma or gap nearest the middle while longer than `maxWords` (default
10) or `maxSeconds` (default 4). Each shows from its first word − lead to
its last + hold (never past the next), revealed on its words. They are
made again on every open and are not saved, so a new take re-times them;
edit one and it is yours from then on; delete one and its piece goes into
`"skip": [n]` so it stays deleted.

Generators fire on words too: `"pulse": {"on": {"words": ["Euclid",
"free"], "of": "intro"}, "amount": 0.05, "decay": 0.25}`, `"flash": {"on":
{"sentences": "start", "of": "intro"}, …}`, `"shake": {"on": {"words":
"emphasised", "of": "intro", "top": 3}}`. `words` takes `"all"`, a list of
indices, a list of texts (every time each is said), or `"emphasised"` — the
most prominent words, `top` of them (3) or those `above` a prominence of
0–1, which promo reads from the audio (loudness, pitch movement, length)
and keeps in the take's record. `sentences` takes `"start"` or `"end"`.
A `range` may be `{"sentence": 2, "of": "intro"}` or `{"words": [3, 9],
"of": "intro"}`. Decay and duration stay seconds or beats.

Sequences cut on words: an entry's `"until": {"sentence": 3, "of":
"intro"}` (or any position — `{"bar": 9}`) ends it there, and the next
starts there. One slide per sentence: `{"layers": ["s1", "s2", "s3"],
"per": "sentence", "of": "intro", "lead": 0.1, "hold": 0.5}` — slide k
lasts until sentence k+1 starts, less `lead`; the last until the last
sentence ends, plus `hold`. Fewer slides than sentences and the last holds
through the rest; more, and the extras get no slot (validate says which).
`"quantize": "beat"` puts every sentence cut on the nearest beat. The first
slide's own `startTime` opens it (`{"sentence": 1, "of": "intro",
"offset": -0.1}`).

Over other layers: `"during": {"layers": ["l1", "l3"], "lead": 0.28,
"hold": 0.38}` runs a layer from the earliest start among them, less
lead, to the latest end, plus hold (negative ends it inside: a title
card over a hook comes down during the hook's fade) — a scene's still
over its lines. With
the lines chained by `after` (offset 0.18) and each playing its take out
(`"durationRule": {"kind": "fitContent"}`), a dialogue show lays out with
no seconds written, and re-times when a take changes.

## Beat effects — pulse, shake, flash, punch, generator, onbeat

Three generators make keyframes on the beat grid of a layer's clock
(see beats), so an edit punches, shakes or flashes in time:

- `pulse` on a layer: `{"every": "downbeat", "property": "viewport",
  "amount": 0.04, "decay": {"beats": 0.5}, "range": {"bar": 9, "bars": 4}}`.
  `property` is `viewport` (the window tightens by 1/(1+amount) about its
  centre: a zoom punch), `placement` (the box's height or width grows by
  1+amount, or the zoom of a layer placed by zoom) or `opacity` (plus
  amount, within 0..1). On each grid point the value peaks one frame after
  the beat and eases back over `decay` (half a beat by default).
- `shake` on a layer: `{"on": "beat", "amplitude": 8, "decay": {"beats":
  0.25}}` — the layer kicks `amplitude` canvas px out, half back, a
  quarter, then home, in a direction fixed by the layer and the beat. Any
  kind: a picture or drawing moves its box, a caption its placement (its
  own, or where its margins put it).
- `flash` in `compositionSettings`: `{"on": "downbeat", "colorHex": "FFFFFF",
  "opacity": 0.6, "duration": {"beats": 0.25}, "blendMode": "screen"}` — a
  full-canvas colour over everything, up to `opacity` on each grid point,
  gone over `duration`.

`every` and `on` mean the same: `beat`, `downbeat`, `bar`, or
`{"beats": n}` for every nth beat. `range` limits the points:
`{"bar": 9, "bars": 4}`, `{"beat": 17, "beats": 8}`, `{"section": "drop"}`
(a label or index from promo_beats), or `{"from": …, "to": …}` (seconds or
beat positions); always inside the layer's own window. Each takes one
object or a list. Over keyframes of its own a pulse follows them.

What they make are ordinary keyframes (and, for a flash, one drawing layer
with its drawing) — every renderer draws them, explain and the apps show
them — tagged as the generator's, made again on every open (so a new song
re-times them) and never written to the file. Edit one generated keyframe
and it is yours: it stays, and that grid point is left alone. Edit the
flash layer, or delete it, and the flash generator goes with it.

## Transitions — transition, transitionIn, transitionOut, fade, fadeIn, fadeOut, wipe, dissolve, opacity, edge

- The rule of the format: transitions dress an EDGE OF VISIBILITY — a
  layer's own start and end here, a content swap mid-life on a swap
  keyframe — while keyframes animate properties. The two compose (the
  envelope multiplies over the choreography), so neither has to know
  about the other.
- `transitionIn` / `transitionOut` are how a layer ENTERS and LEAVES
  when a plain fade is not it: { "kind": "wipe", "from": "left",
  "duration": 0.5, "easing": "easeOut" }. Ten kinds. `wipe` reveals
  the picture from an edge without moving it — the picture stays put
  and its edge travels. `slide` brings it in from beyond that edge
  of the FRAME, so a layer already near an edge still starts fully
  outside. `push` slides the new material in and shoves the old out
  the opposite side — it only has something to push at a resource
  swap, so at a layer's own edge it behaves as a slide. `scale`
  grows the layer into place, with a short fade so it does not pop.
  `fade` is fadeIn/fadeOut as an object. Five more ride the image
  effects (rung 25 — an older reader plays each as a fade): `blurDissolve`
  fades with a blur that sharpens as it arrives (and, at a swap, blurs
  what it replaces); `zoom` comes in from 35% larger, blurred, and at a
  swap pushes the old material out through the same zoom; `flash` dips
  through white; `glitch` pops in under a burst of torn bands and
  split colour channels; `dip` goes through black — hidden for the
  first half, fading in over the second, the old material fading out
  over the first. A project using any of the five carries
  `minReaderVersion: 25`. `from` is left / right /
  top / bottom, the edge the motion starts at; on the way OUT what
  remains collapses towards it. Absent, a wipe comes from the left,
  a slide from the bottom, a push from the right; fade and scale
  ignore it. `easing` shapes the ramp — the fadeIn/fadeOut shorthand
  is linear by definition, so a fade with a curve is written as the
  full object. fadeIn: 0.3 and transitionIn: { "kind": "fade",
  "duration": 0.3 } say the same thing — prefer the shorthand; a
  layer carrying both renders the transitionIn and promo_validate
  says so. Transitions MULTIPLY with opacity keyframes rather than
  replacing them; a transition longer than the layer is clamped to
  it; a transitionOut, like a fadeOut, needs the layer to have a
  `duration`. Background layers are the frame itself and do not
  transition.
- `fadeIn` / `fadeOut` on a LAYER, in seconds, are the shorthand for
  the four opacity keyframes every fading layer otherwise repeats.
  They are an ENVELOPE, not a replacement: the fade multiplies
  whatever the opacity keyframes resolve to, so a layer can fade in
  AND dip to 50% in the middle, and neither has to know about the
  other. A fadeOut counts back from the layer's end, so it does
  nothing on a layer with no `duration` — that layer runs to the end
  of the project, which the layer itself cannot see.
- On an AUDIO layer the fades are its sound: `fadeIn`, `fadeOut` and a
  transition's envelope scale its level, under its gain keyframes. A
  video layer's dissolve stays the picture's; key `gain` for its sound.
- opacity is 0..1 and defaults to 1. Cross-dissolve by overlapping two
  layers in time and fading one down as the other comes up.
- Give a swap keyframe a `transition` and it stops being a cut:
  { "time": 4, "resourceID": "<the next image>", "transition":
  { "kind": "wipe", "from": "left", "duration": 0.6 } } draws BOTH
  resources for those 0.6s — the outgoing one whole, the incoming
  one wiping, sliding, pushing or fading in over it. That is the
  crossfade between clips, and it needs no second layer. Same shape
  as transitionIn, and the one place `push` has old material to push
  out. A swap naming a missing or wrong-kind resource is skipped,
  transition included, so a deleted image degrades to a cut rather
  than cross-fading a picture with itself. Distinct from
  transitionDuration on the same keyframe: that ramps VALUES (zoom,
  position, opacity), this blends MATERIAL — a keyframe can carry
  both and they do not interact.

## Swaps — swap, resourceID, transport, sourceTime, playback

- A keyframe may carry `resourceID`, swapping what the layer shows
  while everything else animates through it — a sequence on ONE
  layer instead of several with duplicated keyframes. By itself it
  is a STEP landing at the keyframe's own time: there is no halfway
  between two images, and on a keyframe that only swaps,
  transitionDuration has nothing to ramp and does nothing. The
  layer's own resourceID shows before the first swap. Caption, drawing
  and background layers swap to a resource of their own kind. A VIDEO
  or IMAGE layer swaps among pictures — a clip, a still or a
  composition (a composition is the takeover); clocked material
  arrives where the keyframe's `sourceTime` says, or, with none,
  wherever the layer's clock already is, and a still ignores the clock.
  The layer's SOUND stays its own resource's: a swapped-in clip or
  composition is picture only. Anything else is ignored, and
  promo_validate names it. A caption swap replaces the
  WORDS (each caption resource carries its own text and style), a
  drawing swap the marks. Height is preserved across a swap (it is
  canvasHeight * zoom) while width follows the new source's aspect,
  anchored top-left.
- The CONSUMER'S TRANSPORT (rung 47). A clocked resource — a video, an
  audio, a composition, a sprite sheet, a picture on a model's screen —
  runs from its beginning on the layer's clock by default. The layer
  that plays it decides what happens to that clock, by keyframes of its
  own: `"sourceTime": 12` is a SEEK — from this keyframe the material
  stands at 12 s of its own; `"playback": "pause"` stops its clock on
  the frame it is on (and its sound), `"playback": "play"` resumes it,
  a state held until the next keyframe that says. Both are steps, not
  ramps. "Static until it takes control" is `pause` on the first
  keyframe and `play` on the takeover. Two layers may play one
  composition at different points, or one paused; the same clocks
  compose in order — the layer's local time, the transport, then the
  resource's own trims, speed, media cuts and beyondEnd. A project using
  the transport, or a swap across kinds on a video or image layer, carries
  `minReaderVersion: 47`.

## Motion — motionPath, path, curve, arc

- motionPath bends the route between two keyframes without moving
  either end. It names a `path` resource, whose drawn coordinates
  never reach the canvas: the stroke's start is fitted onto the
  previous keyframe's position and its end onto this one's, absorbing
  the scale, rotation and placement it was drawn at. So one curve is a
  swoop for any pair of keyframes at any distance or angle, the bulge
  scaling with the distance, and progress is measured in DISTANCE so
  the move keeps a constant speed through the curve. Optional
  `flipped` mirrors it across the straight line between the
  keyframes; `startAt`/`endAt` are fractions of its length, so a
  partial range trims a tail and startAt above endAt runs it
  backwards. A CLOSED path — one whose ends meet — has no chord to
  aim with, so it is an ORBIT: it plays at its own drawn size around
  the previous keyframe's position and ignores the next one's, which
  means both keyframes want the SAME position or the layer circles
  and then jumps. Two keyframes at one position likewise have no
  direction to fit to, so any path there plays at its drawn size.
  Only position
  follows the path — zoom, rotation and opacity ramp as usual. Without
  a motionPath a layer moves in a straight line.
- A `path` resource is pure metadata, like a caption: no file, never
  reported missing. Its points are [x, y] PAIRS, not {"x":…} objects,
  which is how a point is encoded everywhere in this format.
  `controls` holds 0, 1 or 2 of them — a line, a quadratic curve or a
  cubic; anything past the second is ignored rather than refused.
- No resource needed for a route of straight legs: `"motionPath":
  { "points": [[0, 0], [1, -1], [2, 0], [3, -1], [4, 0]] }` — a
  zigzag, a hop, footprints stepping — fitted the same way, first point
  onto where the move starts, last onto where it ends.

## Viewport — crop, pan, zoom, kenburns, sprite, sprites, sampling, pixel

- `viewport` is the WINDOW a layer shows of its source: exactly
  [x, y, w, h] in UNIT source coordinates — [0,0,1,1] is the whole
  frame, [0.25,0.25,0.5,0.5] the middle at 2x. Image and video
  layers only. Unlike a swap it RAMPS: the four numbers interpolate
  like zoom, honouring transitionDuration/transitionPercent, and the
  ramp IS the visible zoom-and-pan — the way to follow an app's
  focus through a high-resolution screen recording. The layer's OWN
  rect on the canvas (position, zoom, corner radius, border) does
  not move; only what it shows does. The layer lays out as what it
  shows: drawn height stays canvasHeight * zoom, width follows the
  window's aspect, so keep w == h to preserve the layer's shape
  (unit coordinates make equal shares of width and height match the
  source's own aspect). Keep windows inside 0..1 — the renderer
  clamps a window that hangs outside back in, size first. Zoom past
  sourceHeight/canvasHeight upscales the source. A motion path never
  bends a viewport move: the window always travels straight. On a
  sprite the window is INSIDE the current cell.
- `sprite` on an IMAGE reads that file as a grid of frames instead of
  one picture, cycling over the layer's local time. It is not a
  separate layer or resource kind: a sprite layer is an image layer,
  so it moves, zooms, rotates, fades and follows a motion path exactly
  as any image does — the frame is chosen when sampling and the
  movement happens in the geometry, and the two never interact.
  Frames run left to right, top to bottom. `frameCount` is for a sheet
  whose last row is short (10 frames in a 4x3 grid) and stops the
  cycle stepping through the empty cells; absent means the whole grid.
  `fps` is 12 when absent. `frameDurations` is an array of seconds for
  a source that holds some frames longer than others — it must have
  exactly `frameCount` entries, all positive, or it is ignored whole.
  The layer LAYS OUT at one frame's size, not the sheet's: a 256x128
  sheet of 4x2 frames places as 64x64.
- A sprite REPEATS by default, which is the opposite of a video layer:
  its material is a cycle rather than a recording. `beyondEnd: "hold"`
  freezes it on the last frame once the cycle is spent and `"hide"`
  stops drawing.
- `sampling` is "smooth" (the default, bilinear) or "nearest". Pixel
  art needs "nearest" to survive being scaled up, and a sprite sheet
  needs it for CORRECTNESS — smoothing samples across a cell's edge
  and blends in the frame beside it.

## Captions — caption, text, font, fontSize, subtitle, margins, captionStyle

Left or right is a layout, not a mistake — but a `leading` caption still
needs a `leftMargin` (or placement offset) its fontSize clears, and a
`trailing` one a `rightMargin`. validate lays every caption out at its
resolved times (keyframed moves, sizes and a moving reveal included) and
says which edge it runs past or sits within 5% of, when, and the margin
or offset that fixes it.

Hung from a side (`placement.anchor` `bottomLeft`, `left`, `topRight`…),
a caption's LINES still centre inside its box unless `alignment` says
otherwise — a two-line headline in the corner wants `"alignment":
"leading"` (or `"trailing"` on the right), and validate says so when it
is left out. Every caption has a dark plate by default; plain words over
a designed background want `"backgroundOpacity": 0` (set it once as
`subtitleBackgroundOpacity` in compositionSettings for the whole film).
Font families are the system faces listed below: a headless render on
Linux uses the nearest installed face for the Apple names, and a font
file of the project's own is not read yet — a brand face renders the
same everywhere only through the apps on macOS/iOS.

A CAPTION is typography, said in its own words: `fontSize` on a keyframe
is the size in points (its own field; the legacy spelling on a caption
layer was `zoom` carrying points, which is read forever — `fontSize` wins
when both are present). `captionStyle.placement` hangs the caption box in
the same placement language media layers use — `{ "anchor": "bottom",
"offset": [0, -40] }` — where only `anchor` and `offset` are read: the
box's size is the text at its fontSize plus padding, and validation names
a height/width/mode here. With a placement present the margins keep only
their other job, the WRAP width; without one the caption sits where the
margins have always put it. Both fields are rung 18. To MOVE a caption,
key `placement` on its keyframes (anchor and offset again): the box
travels between the rules' positions on the keyframes' ramps, the style's
placement standing wherever no keyframe says otherwise — `{ "anchor":
"left", "offset": [-400, 0] }` at 0 and `{ "anchor": "center" }` at 1.2
flies a title in from the left.

- Captions are placed by the subtitle margins (subtitleVerticalMargin
  measured from the TOP of the canvas) — or by `captionStyle.placement`,
  which wins and leaves the margins their wrap-width job (see the
  typography paragraph near the top) — or, keyframed, by `placement` on
  the layer's keyframes, which wins over both while the layer keys one:
  the box travels between the rules' positions. On a placed caption a
  keyed verticalShift does nothing and a keyed horizontalShift only moves
  where the words wrap; validation says so.
- A caption keyframe animates its size as `fontSize`, in points. The
  LEGACY spelling reused the transform fields with absolute values —
  zoom = font size, verticalShift = vertical margin, horizontalShift =
  left margin — and is read forever, with `fontSize` winning when both
  are present. Either spelling interpolates like any other value, so a
  title can start small and animate into place. An omitted field falls
  back to the base style, not to the previous keyframe.
- Every caption look field follows one rule: what THIS caption's
  captionStyle says, then what the composition says. Leaving a field
  out is how a caption follows the project; there is no separate
  "inherit" value. The pairs, per-caption first: `fontSize`
  (`subtitleFontSize` — one caption can be far larger than the
  composition default), `fontFamily` (`subtitleFontFamily`),
  `isBold` / `isItalic` (`subtitleBold` / `subtitleItalic` — and
  `weight` above wins over both `isBold` and `subtitleBold`),
  `textColorHex` (`subtitleColorHex`), `alignment`
  (`subtitleAlignment`) — "leading" / "center" / "trailing",
  defaulting to center, and it aligns the LINES inside the caption's
  box as well as the box inside the margins, so a two-line headline
  centres both of its lines; `backgroundColorHex` / `backgroundOpacity` /
  `padding` / `cornerRadius` (`subtitleBackgroundColorHex`,
  `subtitleBackgroundOpacity`, `subtitleBackgroundPadding`,
  `subtitleBackgroundCornerRadius`), `leftMargin` / `rightMargin` /
  `verticalMargin` (the subtitle margins), the stroke and shadow
  fields above, and `reveal` (`subtitleReveal`). Font families:
  "system", "rounded", "serif", "monospaced", "helveticaNeue",
  "avenirNext", "gillSans", "futura", "trebuchetMS", "georgia",
  "palatino", "timesNewRoman", "americanTypewriter", "courierNew",
  "chalkboard", "markerFelt", "snellRoundhand".

## Type — typography, tracking, weight, lineHeight, stroke, outline, depth, extrude

- `tracking`, `weight` and `lineHeight` are the three controls a
  designed headline needs, per caption (there is no composition-wide
  default for them, and a caption that says nothing is laid out
  exactly as it always was). `tracking` is letter spacing in points at
  the caption's own size — open a small eyebrow line out (+6) and
  tighten a big headline (−1.4); the gaps between the letters grow,
  and the box grows with them. `weight` picks the face outright:
  "ultraLight", "thin", "light", "regular", "medium", "semibold",
  "bold", "heavy", "black" — it wins over `isBold`, which only ever
  chose between regular and bold, and "heavy" is where a store
  headline usually lives. A weight the FAMILY does not have snaps to
  the nearest one it does, rather than wandering to another typeface:
  ask a family that stops at bold for "black" and you get its bold. `lineHeight` is line spacing as a multiple
  of the font size, 1.25 unless said; ~1.05 keeps a two-line headline
  reading as one block. A project using any of the three carries
  `minReaderVersion: 42`.
- `strokeColorHex` / `strokeWidth` put an OUTLINE round the glyphs, and
  `shadowColorHex` / `shadowOpacity` / `shadowRadius` / `shadowOffset` a
  soft shadow under them. This is what lets a caption sit straight on
  FOOTAGE with `subtitleBackgroundOpacity: 0` — plain white text over a
  bright frame is mush, and a plate reads as a subtitle bar rather than
  a caption. Both live INSIDE `subtitleBackgroundPadding`: the caption
  box is text-plus-padding, so a stroke wider than the padding is
  clipped rather than moving the caption. Give a stroked caption more
  padding than a plain one. Composition-wide defaults are
  `subtitleStrokeColorHex` / `subtitleStrokeWidth` /
  `subtitleShadowColorHex` / `subtitleShadowOpacity` /
  `subtitleShadowRadius` / `subtitleShadowOffset`; both are OFF
  unless asked for.
- `depth` (rung 27) makes extruded type by stacking: `"depth":
  { "count": 6, "offset": [2, 2], "shade": 0.6, "colorHex": "000000" }`
  draws `count` copies of the caption under its face, each `offset`
  canvas px further along and shaded `shade` of the way to `colorHex`
  (default black; a palette name works), so the words read as solid
  letters with a side — pick the offset from where the light is. A
  reveal extrudes each arriving piece the same way. A project using it
  carries `minReaderVersion: 27`. LEGACY: this is the flat compositor's
  2.5D; a title with a real side is a text body (rung 34, see Models),
  and `promo_validate` says so.

## Cards — card, cards, paper, plate, runs, styled runs, two colours, fitWidth, fit, index card, tag, tape, tilt

A caption can be a paper card, with no picture drawn for it:

    "captionStyle": { "fontSize": 64, "weight": "heavy",
      "alignment": "leading", "textColorHex": "2A1F1A",
      "plate": "indexCard", "fitWidth": 0.55,
      "placement": { "anchor": "topLeft", "offset": [80, 70] },
      "runs": [ { "text": "HOW LUCY SHOWED" },
                { "text": "WALKING CAME FIRST", "colorHex": "B0522F" },
                { "text": "Milo & Dot · Nov 24, 1974", "fontSize": 30,
                  "weight": "medium" } ] }

- `runs` are the caption's text in pieces, each its own `fontSize`,
  `colorHex` and `weight` (what a run leaves out the caption says),
  each on a new line unless `"sameLine": true`. They are what is
  drawn: leave `captionText` out, or the same words.
- `plate` draws paper behind the text instead of the flat panel:
  `indexCard` (cream, ruled, a torn foot, a soft shadow), `tag` (a
  kraft luggage tag, point and punched hole on the left) or `tape`
  (masking tape with torn ends). `backgroundColorHex` tints the
  paper; the composition's default panel colour does not.
- `fitWidth` (0–1 of the canvas width) shrinks the type until the
  widest line fits — never grows it — so no `fontSize` is guessed.
- `rotation` on the caption's keyframes tilts the card (−2.5 is the
  hand-placed look) and ramps like a picture's.

## Reveal — kinetic, typewriter, reveals

A reveal can arrive on a narration's words instead of at its own pace —
`"sync": {"of": "intro"}`, topic `speech cuts`.

- `reveal` in a caption's style makes the text arrive a piece at a
  time — a typewriter, word-by-word kinetic type, a karaoke
  highlight. A RULE, not keyframes, so it survives editing the words
  or the font: { "by": "word", "mode": "wipe" }. `by` is "character"
  (grapheme clusters — an emoji is one keystroke), "word" or "line".
  `mode` is one walk across the units, differing in what a unit does
  as its turn comes: "wipe" types it on (the unit is simply there);
  "fade", "rise" and "scale" give each unit its own little arrival,
  several in flight at once, so the caption assembles itself; "flip"
  (each unit turns in about its own centre, in perspective), "tumble"
  (rises while it rights itself from a lean) and "slide" (in from the
  right) are the kinetic arrivals, rung 28;
  "highlight" shows the whole caption and tints the current unit —
  karaoke — and wants a `highlightColorHex`, or the tint is the text
  colour and invisible. `unitSeconds` is how long ONE unit's arrival
  takes, and is the only difference between kinetic type and a
  typewriter: wipe is unitSeconds at zero. Absent, each unit
  overlaps its neighbour by half an arrival, which is what makes a
  stagger read as one motion rather than a queue. `rise` is how far
  a rise travels, in line heights (0.5 when absent — a proportion,
  so it survives any rendering density). Pace is `secondsPer` (per
  unit) or `seconds` (the whole caption), one or the other —
  promo_validate names the conflict; with NEITHER, the reveal
  spreads across the layer's own duration and lands with the
  caption. `easing` here shapes the walk across units, not each
  unit's own arrival. The caption is laid out WHOLE and then
  revealed: it never re-flows as it types, a wrapped caption
  finishes one line before starting the next, and a staggered word
  arrives in the place the layout gave it. A wipe crops the plate
  along with the text, so a caption with a background appears to
  grow its box — set subtitleBackgroundOpacity: 0 for the plate-less
  look most typewriters want. `subtitleReveal` in
  compositionSettings is the default every caption falls back to; a
  caption's own reveal overrides it.

## Backgrounds — background, gradient, gradients, backgroundGradient, plate

- A `background` RESOURCE is what a background LAYER shows when its
  `resourceID` names one: `{ "kind": "background", "filename":
  "plate.png", "background": { "fill": "stretch|fit|tile", "colorHex":
  "0E1726", "gradient": { …same shape as backgroundGradient… },
  "anchor": [0, 0] } }`. The colour/gradient are the plate's own
  ground (gradient wins); an image `filename` draws over it per
  `fill` — stretched edge to edge, aspect-FIT with the ground showing
  around it, or TILED from `anchor` (unit canvas coordinates, the
  gradient precedent) at the image's own pixel size times `scale`
  (2 draws each tile twice as large; absent is 1). The image's NATIVE
  size sets the tile — declare `pixelWidth`/`pixelHeight` on the
  resource so previews rendering from downsampled bitmaps agree with
  exports. Background
  plates are scenery, not media: never bordered, cornered or
  shadowed. The background layer's KEYFRAMES compose as everywhere
  else: `colorHex`/`gradient` keyframes override the plate's ground
  on the usual ramps, a keyframe `resourceID` REPLACES the plate (the
  swap rule now covers background layers), and the layer's
  shift keyframes scroll a tiled plate's anchor on the eased position
  track. The kind decodes strictly, so a project holding one refuses
  to open in older readers.
- A gradient's `start`/`end` (and `repeat`) may be OMITTED on a
  background LAYER keyframe's gradient: absent geometry is pulled
  from the PLATE's gradient at every read — so a keyframe that only
  recolours follows the plate's later angle/width edits live, and
  only a keyframe that states geometry freezes it. A plate (or
  settings gradient) with absent geometry uses the canonical default
  for its kind: linear top→bottom, radial centre→corner.
- backgroundGradient replaces the flat backgroundColorHex, which
  stays as the fallback. `kind` is linear (colours run from `start`
  to `end`) or radial (outward from `start`, reaching the last stop
  at the distance of `end`). `start`/`end` are in UNIT canvas
  coordinates — [0,0] top-left, [1,1] bottom-right — so one gradient
  survives being rendered at several canvas sizes. Up to 8 `stops`,
  each a colour and a position 0…1; out of order or out of range is
  sorted and clamped rather than refused. `repeat` is clamp (the
  default), repeat or mirror.
- A background LAYER's keyframes may carry a `gradient` of the same
  shape, which is how it animates — and animating the axis with a
  repeating ramp is how a gradient SCROLLS: shift `start` and `end`
  by exactly one axis length and the pattern returns to itself, so
  the loop has no seam. Under `clamp` the same animation only drags
  two flat regions across the canvas. `mirror` folds each tile, so it
  cannot band even when the end colours differ. Two gradients blend
  only when `kind`, `repeat` and stop count all match; otherwise the
  change CUTS at the later keyframe, because there is no meaningful
  halfway between a three-stop linear and a two-stop radial.

## Palette — palettes, colour, colours, color, colors, roles, theme

- `palette` in compositionSettings names colours the project can
  reuse: [{ "name": "accent", "colorHex": "5B8CFF" }, …]. ANY colour
  field may then hold "@accent" instead of a hex value — background,
  border, caption colours, gradient stops, a background keyframe's
  colorHex. Matching ignores case. A name the palette does not
  define does NOT fall through to that field's own default: the
  reference is handed on unchanged, fails to parse as hex, and
  renders BLACK. `promo_inspect` lists undefined names, and it is
  worth reading its output, because the app's editing canvas draws
  unresolved caption text WHITE — so an undefined name can look
  right while you are working and ship invisible. Use it when a
  colour appears more than once — re-skinning a project then means
  editing one entry rather than hunting every occurrence. Colours
  are stored as
  bare `RRGGBB`; a leading `#` is accepted on read.
- A `palette` RESOURCE carries the same entries as a reusable
  definition: `{ "kind": "palette", "filename": "", "displayName":
  "Studio Dark", "palette": [{ "name": "canvas", "colorHex":
  "101014" }, …] }`. `compositionSettings.paletteResourceID` records
  which one the project follows; `compositionSettings.palette` is its
  MATERIALIZED copy — the app rewrites it from the resource on open
  and save, and every resolver keeps reading `settings.palette`, so a
  hand-authored document may simply write `palette` and skip the
  resource entirely. When authoring both, keep them consistent: the
  resource wins on the next open.
- Eight entry names are ROLES — reserved names with a stated job, so
  a palette describes a look rather than a bag of colours: `canvas`
  (the ground behind everything), `text` (caption type), `text-bg`
  (the plate behind caption type), `edge` (borders and rules around
  media), `caption-outline` (type's outline, for sitting on footage),
  `caption-shadow` (the caption's drop shadow), `media-shadow` (the
  shadow under a picture or video), and `highlight` (a revealed word
  or line as it arrives). A role is only a NAME; there is no role
  field, and nothing resolves differently. Write a palette that states
  all eight and point the matching settings fields at them —
  `backgroundColorHex: "@canvas"`, `subtitleColorHex: "@text"`,
  `subtitleBackgroundColorHex: "@text-bg"`, `videoBorderColorHex:
  "@edge"`, `subtitleStrokeColorHex: "@caption-outline"`,
  `subtitleShadowColorHex: "@caption-shadow"`, `videoShadowColorHex:
  "@media-shadow"`, `subtitleReveal.highlightColorHex: "@highlight"` —
  and re-skinning the whole project is one palette swap.
  State ALL EIGHT in any palette meant to be swapped in: a palette
  missing a role leaves documents that followed a previous one
  pointing at a name nobody defines, which renders black. Any other
  name is freeform and nothing is wired to it; `accent`, and ramps
  like `accent1`…`accent4` for gradient stops, are the conventional
  ones.
- A palette resource may also carry a `captionStyle` — the
  typography that goes WITH its colours, and the reason the app calls
  one a THEME. Only the non-colour fields are read from it (weight,
  alignment, size, margins, plate opacity, stroke and shadow
  strength): colour comes from the roles, so that nothing has two
  sources. The app folds it into the `subtitle*` defaults when a
  project SELECTS the theme, and only over fields still holding their
  default — a size someone chose stays theirs. Colours differ: the
  app points the settings field at the role (`"@text"`) rather than
  filling in its value, which is what lets a later theme re-skin the
  project without rewriting anything. Both are app conveniences; a
  hand-authored document can simply write the `subtitle*` values and
  the `@role` references it wants, and the renderer neither knows nor
  cares which put them there.

## Frames — frame, device, border, shadow, libraryID

- `frame` on an image or video RESOURCE (or on one `imageCuts`
  entry) dresses every layer that places it: `{ "kind":
  "none|border|device", "borderColorHex": "@edge", "borderWidth": 12,
  "cornerRadius": 0, "material": "spaceBlack", "tiltY": 0, "tiltX": 0,
  "bezelFraction": 0.03, "depthFraction": 0.06 }`. "border" draws a
  rounded outline of `borderWidth` and `cornerRadius`, both authored
  against a 1080-wide reference and scaled to the canvas, replacing
  the composition-wide `videoBorderWidth`/`videoCornerRadius`.
  "device" instead builds a 3D BOX around the picture: a body of
  `material` (spaceBlack, naturalTitanium, silver, gold, deepBlue, or
  the matte plasticWhite / plasticBlack / plasticBlue / plasticRed /
  plasticGreen / plasticYellow / plasticPink), a bezel of
  `bezelFraction` and a side depth of `depthFraction` — both as a
  share of the screen's short edge — turned in 2.5D by `tiltY`
  (around the vertical axis) and `tiltX` (around the horizontal),
  in degrees, so the box's side faces come into view. A layer's
  `tiltX`/`tiltY` KEYFRAMES animate the slab's turn from there —
  re-baked per frame by the apps; a headless render (CLI/MCP) bakes
  the frame's stored tilt and validate names the difference when
  keyframes animate it. LEGACY: the device frame is 2.5D; a device is
  a BODY (`promo device`, rung 29) with the picture bound to its Screen
  slot, drawn the same everywhere, and `promo_validate` says so.
  Legacy "phone" reads as "device"; any other kind reads as "none",
  because an unknown string is a typo rather than an older frame.
  The slab is built around the picture before the layer is laid out,
  which is why `placement` resolves against the BOX (below) and why a
  slab-framed IMAGE casts no drop shadow — its silhouette is not the
  rect. A "border" frame changes neither. Nothing builds a slab for a
  VIDEO layer, so "device" there degrades to its border: the layer
  keeps the radius and edge the frame states, and casts like any
  other bordered rect.
- Media layers (video/image) cast the same kind of shadow:
  `videoShadowColorHex` / `videoShadowOpacity` / `videoShadowRadius` /
  `videoShadowOffset` in compositionSettings put a soft drop shadow
  under EVERY media layer's drawn rect — corner radius, zoom, rotation
  and transitions included. OFF by default (opacity 0). Radius is the
  penumbra length in canvas px, offset canvas px too; both scale with
  the layer's zoom so a bigger card casts a bigger shadow, and an
  absent offset derives the caption drop: straight down by half the
  blur. A resource's `frame` may override PER FIELD with
  `shadowColorHex` / `shadowOpacity` / `shadowRadius` / `shadowOffset`
  (authored against the same 1080-wide reference as its
  `borderWidth`); each absent field inherits the composition default.
  Masked layers cast nothing, and neither does a slab-framed image —
  their silhouettes are not the rect. A "device" frame on a VIDEO
  layer has no slab to hide behind (see `frame` above) and casts like
  the bordered rect it draws as. Cosmetic like `easing`, so no rung: an
  older reader draws the same layout, minus the shadow.
- `libraryID` on a resource is APP bookkeeping: the record is a link
  into that device's shared resource library, whose folder its
  `filename` resolves in. Renderers ignore it; the reading app treats
  a link it cannot resolve as ordinary missing media; the app's
  ARCHIVE step (the self-contained `.promo` interchange form) embeds
  the referenced files and strips the field. Authoring tools should
  not write it.

## Look — grade, adjustments, blendMode, blend, motionBlur, tilt, tiltX, tiltY

- `adjustments` on a layer is its own colour grade — its pixels and
  nobody else's. NOT an adjustment layer: nothing beneath is
  touched, so the screenshot goes black-and-white while the canvas
  around it keeps its colour.
  { "saturation": 0, "tintHex": "@accent", "tintAmount": 0.4 }.
  `saturation` 1 is untouched, 0 grey; `contrast` 1 is untouched;
  `brightness` is additive around 0; `tintHex` + `tintAmount`
  multiply a gel in (1 is fully gelled) — both halves or it does
  nothing and promo_validate says so. Applied in that order, so
  saturation 0 plus a warm tint reads as a duotone: mono is
  saturation 0 alone, sepia is saturation 0 with tintHex E8B380 at
  0.4. The scalars are keyframe tracks too — `saturation`,
  `contrast`, `brightness` and `tintAmount` on keyframes hold and
  ramp like any other value ("fade to grey"), and a keyframed field
  beats the layer constant of the same name. tintHex itself does not
  animate; a keyframed tintAmount ramps the one gel.
- `blendMode` says how a layer's pixels COMBINE with what is beneath
  them: "multiply" darkens (white drops out — vignettes, shadows,
  paper grain), "screen" lightens (black drops out — glows, flares
  and light leaks ship on black, and this is what makes them usable),
  "add" is pure light, hotter than screen and clipping sooner.
  Absent means ordinary source-over ("normal"). Static, not
  keyframable — nothing interpolates between two blend functions;
  animate the layer's opacity or its grade instead. Only layers that
  draw pixels combine; promo_validate names a blend on a background
  or audio layer.
- `motionBlur` gives a layer its own camera shutter:
  { "shutter": 0.5 }. `shutter` is the fraction of one frame
  interval the shutter stays open — 0.5 is the classic 180 degrees,
  1.0 a full 360; above 1 is clamped, zero or less does nothing, and
  promo_validate names both. What smears is the EDITOR's motion —
  position and zoom ramps, viewport pans, motion paths, rotation, a
  caption's travel, a swap transition's slide — never the footage's
  interior motion, which carries its own camera blur: each source
  frame is decoded once, and which resource shows never smears (a
  cut inside the shutter stays a cut). Per LAYER, absent means
  sharp, and there is deliberately no composition-wide default — a
  composite never shared one exposure, and the usual mistake is a
  smeared caption over sharp footage. The sample count is derived
  from how far things actually move, so a still moment costs nothing
  and renders bit-exact sharp. For a blur that RAMPS, put `shutter`
  on keyframes instead: it holds and eases like every other scalar
  track (the whip-pan idiom — blur arriving with the speed and
  leaving with it), and when any keyframe carries one the keyframes
  WIN over the layer constant, which promo_validate names if both
  are present.
- `tiltX` / `tiltY` (degrees) on an image layer's keyframes tilt a
  device-framed screenshot in 2.5D. They animate like any other
  track; leaving them out keeps the frame's own static tilt. The same
  two fields on a CAPTION layer's keyframes lean the caption in
  perspective — `tiltY` turns a side toward the viewer, `tiltX` the
  top — with the camera the device frames use, so a leaning title and
  a turned phone agree. An extrusion and a reveal lean with it. LEGACY:
  a leaning title is a text body turned by its own `camera` in a stage.

## Masks — mask, maskResourceID, cutout, window

- `maskResourceID` on a video or image layer windows it by a
  DRAWING or an SVG (a `vector` resource, Vectors below): its ink is
  the mask, and the layer only shows where it has ink — a filled oval
  for a porthole, a pen-tool star, a logo. The mask keeps its OWN
  proportions: it is aspect-fitted into the layer's rect and
  centred, so a circle drawn round renders round whatever shape the
  layer is. It does NOT move with the content: a keyframe viewport
  pans and zooms the footage BEHIND the window while the window
  holds still — unless keyframes fly the window itself.
  `maskOffsetX` / `maskOffsetY` (canvas px), `maskZoom` (scale
  about the window's centre, 1 = as fitted), `maskZoomY` (the
  vertical scale when it should differ — absent it follows
  `maskZoom`, which is what keeps the shape honest) and
  `maskRotation` (clockwise degrees) on keyframes move
  the MASK while the footage stays put — the roaming-spotlight shot
  the viewport alone cannot make (paired keyframes can counter-pan
  a translation, never a rotation). Each rides the same eased
  scalar clock as every keyframe track, holds then ramps, and
  composes with the layer's own motion: the layer's rotation tilts
  the window too, the mask fields tilt it alone. Ink is
  ink — fills and strokes both count, and the ink's own opacity
  carries through: 50%-opacity ink shows the layer at 50%; a shape
  with `evenOddFill` makes a ring or a donut hole. `maskInverted:
  true` flips it — the ink becomes the HOLE (a cut-out) instead of
  the window. WHICH drawing is the mask (and the invert flag) is
  static per layer, like blendMode — the placement is what the
  keyframes fly; swaps, transitions, grades, blends and motion blur
  all happen INSIDE the window.
  promo_validate names a mask on any other layer kind, one pointing
  at nothing or at something neither a drawing nor an SVG, and an
  inkless mask drawing. Known
  limit: `imageBorderWidth` / `imageBorderColorHex` still trace the
  rounded rect, not the mask outline, so a border on a masked layer
  is clipped by the window rather than following it. A mask is an
  ordinary drawing resource (Drawings, below).
- A MATTE: `maskResourceID` naming a VIDEO resource — a black-and-
  white clip of the content's own frame, white where the content
  stays (a person cut out of a camera recording), black where it
  clears, grey a soft edge. It is not a window: it is read at the
  content's own source time (trim, speed, loops and pauses carry it)
  and over the content's own frame (a viewport's crop and pan carry
  it too), so it must have the content's shape — any resolution, the
  same aspect and timing; half size is plenty. Brightness is the
  coverage (an ordinary H.264/HEVC file; video's limited range is
  undone by the decoder), `maskInverted` flips it, and on a still
  it plays on the layer's own clock. Placement keyframes do nothing
  on a matte. promo_validate names a matte whose aspect differs
  from the content's.

## Drawings — drawing, shape, shapes, rect, oval, pen, line, cornerRadius

- A DRAWING resource holds its shapes inline — what a drawing layer
  shows, and what a mask is:
    { "id": "<uuid>", "kind": "drawing", "filename": "m.json",
      "displayName": "Oval mask", "addedAt": 0, "imageCuts": [],
      "disabledAudioTrackIndices": [],
      "drawing": { "shapes": [ { "id": "<uuid>", "kind": "oval",
        "points": [[0, 0], [100, 100]], "strokeColorHex": "FFFFFF",
        "strokeWidth": 1, "fillColorHex": "FFFFFF",
        "arrowStart": false, "arrowEnd": false } ] } }
  Shape `kind` is pen, line, oval or rect; `fillOpacity` /
  `strokeOpacity` are optional 0..1. A `rect` takes the same two
  corner points and an optional `cornerRadius` (canvas px, clamped to
  half the shorter side, so a large one gives a pill) — this is the
  accent bar, the plate behind a headline and the rounded window a
  screenshot sits in, and as a MASK it is the rounded rect itself. A
  project using a rect or a corner radius carries
  `minReaderVersion: 42`.
- A drawing's points are in its OWN space, not the canvas's: the layer
  scales the bounds of all its shapes to fit the canvas (centred, like
  a picture of that aspect), then applies zoom, shifts or `placement`.
  One `rect` from [100,100] to [200,150] on a 640x360 canvas therefore
  fills the canvas height as a 2:1 box — it does not draw a 100x50 bar
  at (100,100). To lay a drawing out in canvas pixels, give it the
  canvas as its bounds: add a `rect` from [0,0] to [canvasWidth,
  canvasHeight] with `strokeOpacity: 0` and `fillOpacity: 0` — then
  every point is a canvas pixel, with no placement needed.

## Builds — build, builds, steps, step, anchors, anchor, draw, show, hide, hold, 2D animation, whiteboard, diagram that builds

A drawing can BUILD: its shapes arrive and leave in steps, each with a
transition, and the drawing then has a length. It is still a drawing
resource shown by a drawing layer; at rest, every step done, it is
exactly the still drawing.

    "drawing": { "shapes": [ … each with an id … ],
      "anchors": [ { "name": "axes", "at": 0 },
                   { "name": "curve", "after": 0.8 },
                   { "name": "label", "after": 1.5 } ],
      "steps": [
        { "at": "axes", "show": ["axis", "grid"],
          "transition": { "kind": "wipe", "duration": 0.5 } },
        { "at": "curve", "show": ["curve"],
          "transition": { "kind": "draw", "duration": 1.2 } },
        { "at": "label", "offset": 0.2, "hide": ["grid"], "show": ["label"],
          "transition": { "kind": "fade", "duration": 0.3 } } ],
      "hold": 1.0 }

- `anchors` are the build's named moments, in order: `at` is seconds
  from the drawing's start, `after` seconds after the anchor before it
  (neither: the same moment as it).
- A step lands on an anchor (`at`, its name), moved by `offset` seconds
  either way; several steps may share one. With no `at` it lands where
  the step before it did. `show` and `hide` list shape ids;
  `transition` is a layer transition (`fade`, `wipe`, `slide`, `push`,
  `scale`, `zoom`, `flash`, `dip` …) worn by those shapes, plus `draw`:
  a stroke drawn as if by pen, a fill coming in over its last third.
  No transition is a cut.
- A shape no step names is there throughout. One whose first step
  shows it waits for that step; one whose first step hides it is there
  until then.
- A wipe crosses the step's own shapes, not the whole drawing; a scale
  grows from them; a slide comes in from the drawing's edge. The drawing
  keeps its place on the canvas throughout.
- Length: the last step's end (its time plus its transition) plus `hold`
  (default 1 s). The resource's `duration` is that, written by the core;
  `"durationRule": {"kind": "fitContent"}` on the layer lasts it. After
  the last step the finished picture holds.
- A LAYER showing the build sets its anchors on its own clock, in
  layer-local seconds: `"anchors": { "curve": 2.5 }`. An anchor moves
  its steps and the `after` anchors that follow it; lengths never
  stretch. Two layers showing one build may time it differently, and
  each lasts its own length. The drawing never names anything outside
  itself; only a layer sets times.
- As a mask, a build masks with its finished picture.
- With promo_apply: `{"kind": "patchResource", "resourceID": "chart",
  "patch": {"drawing": {"anchors": […], "steps": […]}}}` writes the
  build (a list is replaced whole; the shapes stay), and
  `{"kind": "updateLayer", "layerID": "chart-layer", "patch":
  {"anchors": {"curve": 2.5}}}` sets a layer's anchor (`null` gives it
  back to the drawing's default).
- promo_inspect lists each build's anchors, steps and length, and each
  layer's own; promo_explain at a time names the step in force and the
  shapes showing, arriving and leaving; promo_validate names a step for
  a shape or an anchor the drawing lacks, a shape shown while showing or
  hidden while absent, and a layer anchor the drawing does not declare.

## Vectors — vector, svg, logo, icon, illustration, outlines, import

- An SVG is a `vector` resource: the file stays in `Resources/`
  exactly as it came, and the core draws it — usvg parses it, resvg
  draws it (on a hardware GPU its painted paths are drawn there to
  resvg's picture, antialiasing aside: a dense file keyed per frame
  stays quick), the same picture on every machine. Add one with `promo
  resource add <project> logo.svg` (or `promo_upsert_layer` with
  `kind: "image"` and the `.svg` as `file`); that is the IMPORT:
    { "id": "logo", "kind": "vector", "filename": "logo.svg",
      "displayName": "Logo", "addedAt": 0, "imageCuts": [],
      "disabledAudioTrackIndices": [], "pixelWidth": 240,
      "pixelHeight": 80,
      "svg": { "size": [240, 80], "outlines": "logo.svg",
               "sourceHash": "<sha256 of Resources/logo.svg>",
               "missingFonts": ["Brand Sans"] } }
  `size` is the file's own size (its width/height, else its viewBox),
  stamped as `pixelWidth`/`pixelHeight` too. `outlines` is written
  only for a file with `<text>`: the text turned into shapes with the
  fonts of the machine that imported it, kept in `Resources/.svg/`,
  so drawing never needs a font. While `sourceHash` matches the file
  the outlines are what draws; edit the SVG and import it again, or
  its text draws nothing. `missingFonts` names a family the import
  did not have — that text is in a fallback face.
- Built-in props: `promo sticker list` names 37 (sun, star, magnifier,
  footprints, brain, sieve, note, cassette, rocket, globe, lightbulb,
  gear, question and exclamation marks…); `promo sticker add <project>
  <name> --colors accent=B0522F` imports one as a vector, its inks
  swapped (`sticker` on promo_upsert_layer the same).
- An IMAGE layer shows it like a picture: `placement`, zoom, shifts,
  a keyframe `viewport`, an `imageCuts` cut (a crop of the drawing
  itself — the cut's `filename` may be empty), transitions, swaps,
  nested compositions. It is drawn at the size it shows, so a zoom
  stays sharp. Vector art is ink, not a screen: the composition's
  default corner, border and drop shadow stay off it unless the
  resource carries its own `frame`. As a mask its alpha is the ink.
- What loads: an `<image>` with an embedded `data:` URI, or a file
  inside the project. A URL or a path outside it is refused and draws
  nothing. A file over 16 MB, past 200 000 elements with every
  `<use>` expanded, or with a filter region over 16 times the picture
  is refused whole. promo_validate names each of these, text without
  outlines and a missing font; promo_inspect lists every vector, its
  size, and the layers that show it or wear it as a mask. Animation
  inside the file (SMIL, CSS) does not play — it draws as its still
  frame, validate says so, and motion comes from keyframes.
- A file in `Resources/` ending `.svg` with no entry is adopted as a
  vector by its derived id, like any media — but only an import makes
  its text into outlines and states its size.

## Vector elements — vectors, svg, elements, overrides, nodes, tiers, setVectorOverride, resetVectorOverride

- ELEMENTS. promo_inspect lists every element of the file (`nodes`):
  its address — the file's `id`, else its path from the nearest
  ancestor with one, `badge/rect[0]` (the tag and its index among its
  siblings of that tag) — the author's name when the file gives one
  (`inkscape:label`, `data-name`, a `<title>`; kept on import as the
  block's `handles`, and accepted wherever an address is), a TIER and
  the reason for it:
  - `A`, any drawn element: `visible`, `opacity`, `transform`
    (`{"move": [dx, dy], "scale": 1.2 or [sx, sy], "rotate": 15}` —
    about the element's own centre, in the picture's CSS pixels) and
    `order` (its place among its siblings, 0 = drawn first);
  - `B`, a painted shape (solid, linear or radial paint), also under a
    clip, mask or filter: A plus `fill` and `stroke` (`RRGGBB`,
    `RRGGBBAA`, or a theme colour `@accent` that follows the palette),
    `fillStops` / `strokeStops` (one colour per stop of its gradient,
    the offsets kept), `strokeWidth`, and `trimStart` / `trimEnd` (the
    share of its stroke drawn, 0–1, the fill untouched; several sub-paths
    draw at one pace; not on a dashed stroke);
  - `C`, a B shape with no clip, mask or filter on it or above it: the
    same edits — plain geometry, the shapes a later point editor takes;
  - `locked`, with why ("kept as drawn — used as a mask", "— a blur
    filter", "— copied elsewhere with <use>", "— a pattern tile"): the
    inside of a mask, clip, pattern, marker or filter, the original of
    a `<use>`, and what the file never draws. Nothing about it changes;
    the element that uses it still takes A.
  A text element takes A and `text`, its words — outlined again with
  the fonts of the machine that sets them, into `Resources/.svg/`
  under a name of their own, so drawing still needs no font.
- OVERRIDES are those edits, kept in the block — the file is never
  rewritten, and with none the picture is exactly the file's:
    "svg": { "size": [240, 80],
             "overrides": [
               { "node": "glyph", "fill": "FF6A00" },
               { "node": "badge", "opacity": 0.6,
                 "transform": { "rotate": 12 } },
               { "node": "tagline", "text": "Now on iPad" } ] }
  Make them with promo_apply: `{"kind": "setVectorOverride",
  "resourceID": "logo", "node": "glyph", "patch": {"fill": "FF6A00"}}`
  merges into the element's override (`null` takes a key back to the
  file's); `{"kind": "resetVectorOverride", "resourceID": "logo",
  "node": "glyph"}` resets one element, and with no `node` every one.
  An edit outside the element's tier is refused with its reason.
  Overrides apply wherever the picture draws — layers, masks, nested
  compositions, the apps' thumbnails. promo_validate names an override
  for an element the file lacks, one its tier refuses, and words not
  yet outlined.
- MAKE EDITABLE: `{"kind": "makeEditableShapes", "resourceID": "logo",
  "nodes": ["wordmark"], "layerID": "L"}` turns tier-C elements (a group
  takes what it draws) into a drawing resource on the picture's frame,
  hides them in the SVG, and puts a drawing layer with the layer's timing
  and layout right above it — the picture unchanged. The core draws the
  shapes and the file both ways first and refuses, naming the element,
  when they would differ beyond antialiasing: a gradient or pattern, a
  dashed stroke, a miter or bevel join, a butt or square cap, a stroke
  under a stretch, an opacity over a fill and its stroke or over several
  shapes, text, a picture, something drawn over it, a key on the layer.

## Vector motion — vectors, svg, nodes, keyed, setVectorNodeKey, removeVectorNodeKey, pop-in

- KEYS. A layer keyframe's `nodes` keys an SVG's elements on the image
  layer showing it — element address → values:
    { "id": "k2", "time": 1.0, "transitionDuration": 0.9,
      "easing": "easeOutBack",
      "nodes": { "badge": { "opacity": 1, "transform": { "scale": 1 } },
                 "glyph": { "fill": "FF6A00" } } }
  Keyed: `visible`, `opacity`, `transform` (`move`, `scale`, `rotate`
  each a track of its own), and on a painted shape `fill`, `stroke`,
  `fillStops`, `strokeStops`, `strokeWidth`, `trimStart`, `trimEnd` —
  the same tiers and the same refusals as an override. `order` and
  `text` are never keyed.
- Each (element, key) is a track on the layer's clock, held then eased
  into each keyframe by that keyframe's ramp, like every keyframe value;
  colours mix as a background colour does; `visible` steps on the
  keyframe that says it. Before the first key the first value holds,
  after the last the last. A key no keyframe writes is the resource's
  override, else the file's. Keys live on the LAYER: one SVG animates
  differently on two layers, and inside a composition it runs on the
  composition's clock (speed, loops).
- With promo_apply: `{"kind": "setVectorNodeKey", "layerID": "logo",
  "node": "badge", "time": 1.0, "patch": {"opacity": 1}, "easing":
  "easeOut", "transitionDuration": 0.9}` merges into the element's keys
  on the keyframe at that time (the layer's seconds), or a new one
  (`null` removes a key); `{"kind": "removeVectorNodeKey", "layerID":
  "logo", "node": "badge", "time": 1.0}` takes them off — with no time,
  every keyframe's; a keyframe left empty goes. promo_inspect marks a
  keyed element `◆ layer: keys`; promo_validate names a key for an
  element the file lacks or outside its tier.
- RECIPE, quick moves with holds: the badge pops in — `opacity 0,
  scale 0.6` at 0.3 s (ramp 0), `opacity 1, scale 1` at 1.2 s
  (`easeOutBack`, ramp 0.9); hold two seconds; the wordmark shifts
  colour — `fill` as drawn at 3.0 s, the new colour at 4.0 s
  (`easeInOut`, ramp 1.0). Nothing sits still longer than a hold.
  DRAW-ON: an outline drawn as if by pen — `trimEnd 0` at 0.4 s (ramp
  0), `trimEnd 1` at 1.6 s (`easeOut`, ramp 1.2), then fade the fill in.

## Media — speed, mediaCuts, cuts, beyondEnd, loop, fps, speech, narration, provenance, credits, audioFocus, duck, ducking

- `provenance` on any resource says where it came from, for credits and
  AI labels: `{"tool": "ace-step", "model": "v1.5", "license":
  "Apache-2.0", "prompt": "…", "cost": 0, "currency": "USD", "createdAt":
  "2026-10-20T10:00:00Z", "url": "…"}`, every field optional. promo_inspect
  lists it per resource and a `credits` block of what the project uses
  (grouped by tool and licence, costs summed per currency); a render's
  answer carries `credits` for what that render reached.

- speed on a resource or a cut is the playback rate; 1.5 plays half
  again as fast, so the material occupies two thirds of the timeline.
  Audio keeps its pitch, which makes it the cheap way to fit a
  narration line to its beat — better than re-synthesizing, since TTS
  returns a different duration every time it is asked.
- mediaCuts are named sub-ranges of ONE video or audio file, the same
  idea as imageCuts but in time. A layer plays one by naming it in
  `mediaCutID`; without that it plays the resource's own trim. A cut
  may carry its own trimKeyframes, so a single cut can skip a dull
  stretch in the middle. Use cuts instead of importing the same
  recording several times.
- An `audio` layer plays an audio resource, or the SOUND of a video
  resource without its picture — a clip's original audio under a
  different shot, for instance. It plays the video the way a video layer
  would: its cut or trim, speed, volume, every track not in
  `disabledAudioTrackIndices`. promo_validate names one whose video has
  no audio track (or every track disabled); on any other kind of
  resource an audio layer plays nothing, and that is a break.
- `volume` on a resource and `gain` on a layer's keyframes are a
  perceptual fraction 0–1, applied SQUARED: 1 plays as recorded, 0.5 at
  −12 dB, 0.25 at −24 dB, 0.1 at −40 dB. For a level of D dB (D ≤ 0) use
  `volume = 10 ** (D / 40)`: −6 dB is 0.71, −18 dB is 0.35. Neither
  boosts — values above 1 play as 1; loudness up is `normalize` (or an
  eq's gain). A keyed `gain` replaces the resource's `volume` from its
  keyframe on, it does not multiply it. A MIDI track's `volume` is the
  exception: a linear gain 0–2.
- beyondEnd on a LAYER says what happens once it outlives its source:
  "hold" freezes the last frame (the default), "loop" starts over,
  "hide" stops drawing. Without it a layer may not be given a duration
  longer than its material. Looping belongs to the layer, not the
  file — the same recording can loop under one layer and freeze under
  another. `looped` on the RESOURCE is the blunter form of the same
  idea, for material that is inherently a loop: it repeats for every
  layer that plays it.
- `"audioFocus": true` on a layer that makes sound (video, audio, a
  caption's narration) DUCKS every other sound while it plays: music
  and other clips drop under it, it is never ducked itself, and several
  focused layers each duck the rest. The duck is −14 dB (amplitude ×0.2)
  faded over 0.1 s before the layer starts and after it ends. On the
  same layer `"duckDb": -9` sets the depth (−60…0, a duck only lowers)
  and `"duckRamp": 0.4` the fade in seconds (0…5); where two ducks
  overlap, the deeper one holds. For narration over a music bed −8 to
  −12 dB with a 0.3–0.5 s ramp keeps the bed alive; −14 or deeper is a
  clip's own sound taking over. Inside a composition it ducks the sound
  around it on the parent's clock.
- fps is optional and renders at 30 when absent. Screen recordings are
  captured at up to 60, so a scrolling UI demo wants 60 (or 59.94, the
  rate a Mac capture actually reports); 24 makes scrolling judder.
- An audio resource may carry `speech` instead of an existing file:
  { "text": ..., "provider": "openai", "voiceID": "alloy" }. Call
  promo_speak to synthesize it; the app fills in filename and duration.
  `renderedHash` is written by the app — do not set it by hand, it is
  what stops unchanged text from being paid for twice.
- A SONG is `speech` with `"provider": "lyria"` (Google's Lyria, on the
  Google key): `text` is the lyrics, empty for an instrumental, with
  `[Verse]`/`[Chorus]` tags or timed sections (`[0:00 - 0:10] Intro: …`);
  `style` is the music in words (genre, mood, instruments, BPM, key, the
  voice); `seconds` the length asked for; `voiceID` the model,
  `lyria-3.5` (default) or `lyria-3-clip-preview` (always 30 s). The
  receipt covers all of them, and a language's song is sung in it.
  Its words and captions are the lyrics without their tags; `sung`,
  written with the take, is what Lyria says it sang.
  Timed by the local transcriber, else by `sung`'s `[2.7:]` line stamps.

      { "text": "[Chorus]\nShoot it once…", "provider": "lyria",
        "voiceID": "lyria-3.5", "style": "upbeat synth-pop, 118 BPM",
        "seconds": 45 }

## Dialogue — gemini, dialogue, conversation, two voices, speakers, lines, sub-takes, one request

`"provider": "gemini"` speaks through the Gemini API on the Google key (the
same key as Lyria). Its voices are a fixed list — Kore, Puck, Charon,
Zephyr, Fenrir, Leda, Aoede, Achernar, Sulafat and more (`promo_voices
{"provider": "gemini"}`, no key needed). Any language.

A DIALOGUE is each line an ordinary narration resource whose `speech`
names the same `dialogue`, in the order the resources list them:

    { "id": "l1", "kind": "audio", "speech": { "provider": "gemini",
      "voiceID": "Puck", "speaker": "Milo", "dialogue": "scene1",
      "text": "So what's a black hole?" } }
    { "id": "l2", "kind": "audio", "speech": { "provider": "gemini",
      "voiceID": "Kore", "speaker": "Dot", "dialogue": "scene1",
      "style": "warm, brisk", "text": "Gravity so strong even light can't leave." } }

promo_speak asks a dialogue's lines in as few requests as Gemini allows —
up to two speakers each, so a conversation between two people is ONE
request and answers sound like answers — then cuts the take at the pauses
between turns into one file per line. Each line is then a take like any
other: a layer plays it by `resourceID`, `durationRule` fitContent plays it
out, `after` and `during: {"layers": […]}` lay the scene out, captions and
word positions sync to it. Nothing to split or import.

- Any number of speakers: a third voice starts the next request.
- `speaker` is the name the transcript uses (default the voice); `style`
  directs the whole request (all the styles of its lines, joined);
  `model` names another Gemini TTS model.
- Editing one line re-voices its request — the lines that were spoken
  together are spoken together again. `runHash`, written with each line,
  is that request's receipt; do not set it.
- A cut promo is unsure of is named in the promo_speak report: listen to
  that line's start. A take that cannot be cut is asked again line by
  line, and the report says so.
- Gemini returns no word times: lines are aligned like OpenAI takes.
- A Gemini narration with no `dialogue` is one request of its own.

## Languages — languages, localized, localization, translation, translate, language

A project can exist in several languages. The list is on the project;
what differs per language is on each resource:

    "languages": { "source": "en", "targets": ["de", "ja"] }

    { "id": "r1", "kind": "caption", "captionText": "Now on iPad",
      "captionStyle": { "fontSize": 60 },
      "localized": {
        "de": { "captionText": "Jetzt auf dem iPad",
                "captionStyle": { "fontSize": 48 },
                "sourceHash": "a1b2c3d4", "by": "person" } } }

A language's entry is a merge patch over the resource: only the keys it
names change, objects merge, `null` removes. Anything that is a resource's
parameter can differ, and nothing else can: layers, keyframes and the
timeline are shared by every language. A key the entry does not name, or a
language with no entry, shows the source. `id`, `kind`, `addedAt` and
`libraryID` cannot differ, and validate breaks on them.

An entry that names another `filename` brings that file's facts: the
source's `duration`, trims, cuts and pixel size do not carry over, because
they describe the source's file. Restate the ones the new file has; the
`resource` a `promo_media_probe` answers with has them. The file sits in
`Resources/` beside the source's, and a resource from the library stops being
one in that language. A layer that played the whole clip plays the whole of a
language's, a placement rule fits its shape, and validate names a picture of
another shape under fixed numbers, a trim or cut it left behind, and a file
that is not there.

    "localized": { "de": { "filename": "shot.de.png",
                           "pixelWidth": 1290, "pixelHeight": 2796 } }

A composition can have a language's own content. Its entry's `composition`
merges over the source's, and `layers` replaces the source's list whole. A
composition a language owns is written in that language: nothing is translated
into it, so its word references and sizes are read as they stand. Its layers
point at the project's resources, which still answer for the language, and
validate breaks on one that makes a composition contain itself.

    { "kind": "forkComposition", "resourceID": "reel", "language": "de" }
    { "kind": "inComposition", "resourceID": "reel", "language": "de",
      "command": { "kind": "deleteLayer", "layerID": "subtitle" } }

`forkComposition` copies the composition as that language shows it now, words
and sizes already its own. `inComposition` with a `language` edits that copy, and
`setTranslation` with `{"composition": null}` shares the source's again.

A caption with its text on the LAYER has nowhere to keep a translation and
shows the source in every language, and validate warns. A translated caption
is a layer with a `resourceID` naming a caption resource.

`sourceHash` (which source text this came from) and `by` (`"person"` or
`"machine"`) are about the entry. Do not write them: promo_apply's commands do.

    { "kind": "setLanguages", "source": "en", "targets": ["de", "ja"] }
    { "kind": "setTranslation", "resourceID": "r1", "language": "de",
      "patch": { "captionText": "Jetzt auf dem iPad" }, "by": "machine" }

`setTranslation` takes `layerID` to name the caption a layer shows, and moves
text kept on the layer to a caption resource. Changing a resource's text
marks its translations stale: they still show, and validate names them. A
machine never overwrites what a person wrote. A language leaving `targets`
takes its content off every resource.

`promo_strings` lists every translatable string with each language's text
and state. Validate has a Languages block: strings missing and stale per
language, and a warning for a caption that its translation pushes off the
canvas.

Takes per language, and what words do across languages, are under "Language takes". Renders:
a `language` (`--language`) is one code, a list (`de,ja`) or `all`.
The source writes where it always does, any other language into a folder
named for it beside that: `<Name> Exports/de/export.mp4`. One that fails is
named and the others finish. Without it a render is the source.

## Language takes — language take, narration in a language, translated narration, word references in a language, generated captions in a language

A narration in a language is a take of its own. Its words are `speech.text`
in the entry, and it needs its own `speech.voiceID` (and `provider`): a
language is never voiced with the source's by default.

    "localized": { "de": {
        "speech": { "text": "Hallo zusammen", "provider": "elevenlabs", "voiceID": "…",
                    "renderedHash": "…" },
        "filename": "r1.de.mp3", "duration": 2.8 } }

`promo_speak` writes `filename`, `duration` and the receipt, with `language`
naming which takes to buy (one code, a list, `all`; the source by default),
and `check` says what each would spend. Until a language has its take the
source's plays. A layer that played the whole take plays the whole of a
language's and the background covers it; speech values, `during` and `sync`
follow by themselves. Literal seconds do not, and validate says how many sit
in the difference. A script of its own has no `renderedHash`, `placeholder` or
`wordFixes` but its own, and a `speech` naming no text changes nothing yet.
Taking a script back with `setTranslation` (`key`, no `text`) takes its take too.

Scripts written without spaces (Han, kana, Thai, Lao, Burmese, Khmer) have real
words, from one dictionary on every host, so a word reveal lights ダッシュボード whole,
captions break between words, and `{"word": "東京"}` finds a name even when it is
several of the take's words. Thai marks no sentence ends, so a Thai take is one
sentence unless a blank line says otherwise. A caption's Han and kana use a
Japanese or Chinese font when its own font has none (any kana reads as Japanese),
and validate warns when no font on the machine draws a caption's script.

Sentences are what languages share, so keep a translation's sentence count:
`{"sentence": 2}` carries over, and validate says when a language's count
differs. Words do not carry over. Once a language has its own take, a word
reference (`{"word": 12}`, `{"word": "Euclid"}`, a `during`, a pinned `sync`, a
generator's list) becomes the same word when that sentence says it, as a name
does, else the word in the same place in the same sentence, or the same place
in the whole take when the counts differ. Validate lists each one that landed
by its place. `captions` regenerate from the language's script, on its take's
times. A caption a person edited keeps its text and times, and validate lists
it. Until the language has its take, the source's words count, because the
source's sound plays.

## MIDI — midi, sequence, steps, notes, piano roll, instrument, program, drums, loop, tempo map, level, sound effect, soundfont, mid, generated, ace-step

An `audio` resource may carry a `midi` block instead of a recording:
sound authored as MIDI and rendered to an ordinary 48 kHz 24-bit WAV in
`Resources/` (promo_midi headless, the app's editor), which every layer
and effect then plays like any audio. The resource keeps `kind:
"audio"`; the render writes `filename`, `duration`, `looped`, the
receipt `midi.renderedHash`, `midi.bank` and `midi.take {loudness,
gainDb, peakDbfs}` (never set those by hand), and `beatGrid {bpm,
offset: 0, timeSignature}` from the sequence — so the beat detector
never runs on it and a beat clock counts it exactly.

```json
"midi": { "tempo": 120, "timeSignature": [4, 4], "bars": 4,
  "loop": { "from": 1, "to": 5 }, "level": 0,
  "tracks": [
    { "name": "Drums", "bank": "drums", "program": 0, "volume": 0.9,
      "steps": { "resolution": 16, "length": 16, "lanes": [
        { "note": 36, "on": [0, 4, 8, 12], "velocity": 110 },
        { "note": 42, "on": [2, 6, 10, 14] } ] } },
    { "name": "Bass", "program": 33, "pan": -0.2,
      "notes": [ { "t": 0, "d": 1, "n": 36, "v": 100 } ] } ] }
```

- Tracks carry `notes` (beats: `t` start, `d` length, `n` key, 60 =
  middle C, `v` velocity 1–127, default 100), step `lanes`, and
  `controls` (`{t, cc, v}`, `{t, bend}` 0–16383, `{t, program}`). A
  beat is one count of the time signature at `tempo` (default 120, 4/4);
  `tempoMap: [{beat, bpm}]` changes it, and the notes move with it (the
  grid keeps the first tempo, and the render says the tempo changes).
- An imported `.mid` becomes this same block: one track per channel,
  notes and controls inline, its tempo map and meter, and `original`
  naming its bytes in `Resources/.midi/` (kept for a revert; edits never
  touch it). `source: "effect"` with `effect {preset, pitch, length,
  program}` plays a preset: rise, hit, whoosh, ding, stinger, sparkle,
  coin, powerUp.
- Step lanes: `resolution` steps per bar (default 16); `on` lists the
  0-based steps a `note` is struck on across the song — or, with
  `length`, across a pattern of that many steps repeated through the
  bars. `hold` is a hit's length in steps; `swing` 0…1 delays every odd
  step, 1 a full triplet shuffle.
- `loop: {from, to}` is a bar range, 1-based, `to` exclusive: the take
  is exactly those bars, notes held over the end wrapping to the start
  and tails folded over, so a looping layer repeats it seamlessly
  (`looped: true`, no trims). No `loop`: the whole song as a one-shot
  that runs until its tail is silent. `bars` is the song's length
  (default: what the notes reach).
- `program` is the GM program 0–127 (families from 0 piano, 8
  chromatic percussion, 16 organ, 24 guitar, 32 bass, 40 strings, 48
  ensemble, 56 brass, 64 reed, 72 pipe, 80 synth lead, 88 synth pad, 96
  synth effects, 104 ethnic, 112 percussive, 120 sound effects);
  `bank: "drums"` plays the GM drum map (36 kick, 38 snare, 39 clap, 42
  closed hat, 46 open hat, 49 crash, 51 ride) with `program` the kit (0
  standard, 8 room, 16 power, 24 electronic, 25 TR-808, 32 jazz, 40
  brush). `volume` is a linear gain 0–2 (default 1), `pan` −1…1, and
  `mute` / `solo`.
- Every take is normalised: music to −16 LUFS (the normalize stage's
  own default), an effect to −20, under −1 dBTP; `level` (dB) trims on
  top.
- A take is written when a layer uses the resource (a nested
  composition's layers count): promo_midi, `promo midi render` and
  `promo video` settle the used ones; changing the block or the bank
  renders again, anything else reuses the take. promo_validate warns
  "MIDI not rendered" for a used one whose take is missing or stale.
  The bank is GeneralUser GS (bundled in the apps; headless,
  `promoshot-mcp sounds install generaluser`).
- A track with `generated {provider: "ace-step", task: "lego", caption,
  trackName, keyscale, seed, range: {from, to}, file, contextHash,
  status, highPass}` is a generated layer: an audio file in
  `Resources/.midi/`, sample 0 at the take's start, mixed with the
  track's volume/pan/mute/solo (its bytes are in the receipt); a tonal
  one is high-passed at 90 Hz unless `highPass: false`. Made by
  promo_midi `generate` / `promo midi generate` with the music model
  installed; a settle marks it `contextChanged` when
  the notes it heard change (never regenerated silently), and validate
  warns about that or a missing file.

Nested compositions (rung 19). A **composition is a resource**
(`"kind": "composition"`) and it is shown by an ordinary `video`-kind
layer: trims, speed, loop, `beyondEnd`, media cuts, keyframes, placement
rules, transitions and the audio envelope all run the composition's
clock exactly as they run a clip's. The resource's `duration` is the
composition's length; its `pixelWidth`/`pixelHeight` mirror the nested
canvas so a placement rule resolves without knowing the kind. The nested
`composition.layers` are ordinary layers of every kind and reference
**this project's resources by id** — one `Resources/` folder, one
library, one inventory; a nested layer may itself show a composition.
Two rules keep the recursion finite, and the reader refuses a file that
breaks them: a composition may not contain itself, directly or through
others, and the nesting is at most eight deep. `backgroundColorHex` is
the plate under the nested layers, transparent when absent; typography
and the palette are the parent's. A project with a composition carries
`minReaderVersion: 19` — kinds decode strictly, so an older binary must
refuse the file rather than fail halfway through a decode.

Markers and chapters (rung 20). A project may carry `"markers": [ { "id":
"<uuid>", "time": 12.5, "name": "Pricing", "kind": "chapter",
"colorHex": "@accent" } ]` — named moments on the output timeline. `kind`
is `marker` (a note the editors show) or `chapter` (also written into an
exported mp4's chapter list, so a player's chapter menu has it); an
unknown kind reads as `marker`. No render effect. A project with markers
carries `minReaderVersion: 20` — an older reader drops the list on save.

Audio effects (rung 21). A video or audio resource may carry
`"audioEffects": [ ... ]`, applied before the mix, compressor and eq in
list order: `{ "kind": "compressor", "thresholdDb": -18, "ratio": 3,
"attackMs": 20, "releaseMs": 250, "makeupDb": 4 }` (makeup 0…24 dB, after
the compression), `{ "kind": "eq", "frequencyHz": 1000, "widthOctaves":
1, "gainDb": 3 }` (one band per entry). Then, whatever their place in the
list, the core's own stages in this order — the same samples in every
host: each `{ "kind": "deesser", "frequencyHz": 6500, "widthOctaves": 1,
"thresholdDb": -28, "ratio": 4, "attackMs": 2, "releaseMs": 60 }` (only
the band around the frequency is turned down, only while it is over the
threshold — a static eq cut dulls every vowel), then normalize's gain,
then `{ "kind": "limiter", "ceilingDb": -1, "releaseMs": 50,
"lookaheadMs": 5 }` last: no sample leaves above the ceiling (sample
peak; check true peak with `promo loudness`).
`{ "kind": "normalize", "targetLufs": -16 }` is one static gain at the
end of the chain, wherever it sits in the list: the part of the
resource each layer plays (its media cut and trims; the whole file when
it plays all of it), through its other effects, measured as ITU BS.1770
loudness (pauses gated out) and moved to the target, its peak held
under -1.5 dBFS and the gain within ±24 dB. A take whose peaks are
already over the ceiling is never turned down to meet it when it was
asked to come up; validate warns when a normalize lands more than 1 LU
short, and says which limit held it. With a limiter in the chain the
peak ceiling does not hold the gain: the take is measured through the
limiter and moved until it lands within 0.3 LU of the target — the one
step that brings peaky speech to -16 or -14. Headless runs the compressor
and eq with ffmpeg's filters and the apps with AVAudioEngine (within
1 LU of each other); the core's stages are the core's in both.
An unknown kind reads as `none` and is skipped. A project with any
effect carries `minReaderVersion: 21`.

Chroma key (rung 22). A video or image layer may carry `"chromaKey":
{ "colorHex": "00FF00", "tolerance": 0.3, "softness": 0.1 }`: pixels
whose chroma sits within `tolerance` of the colour's (0…1 in the Cb/Cr
plane) become transparent, feathered over `softness` beyond it, before
the layer's grade, border and mask. A palette name (`"@green"`) works.
A project with a keyed layer carries `minReaderVersion: 22`.

Follow the pointer (rung 26). A video resource the Mac recorder made
carries `"pointer": { "samples": [[t, x, y], …], "clicks": [[t, x, y], …] }`
— source seconds and unit coordinates of the recorded picture, samples
kept only when the pointer moved. A layer showing it may carry
`"follow": { "zoom": 2, "smoothing": 0.35, "clicks": true,
"clickColorHex": "@accent" }`: every frame its viewport becomes a window
`1/zoom` of the source centred on the exponentially smoothed pointer
(time constant `smoothing` seconds), clamped inside the picture, and
each click draws a ring that grows and fades over half a second. A rule,
not keyframes — re-trim the recording and it stays true; it wins over
keyframed viewports while present. A project using either carries
`minReaderVersion: 26`.

Auto zoom. The camera eases in to where a screen recording's action is,
holds, and eases back out, or pans straight to the next action when it
comes soon. It is planned into ordinary viewport keyframes, each tagged
`"auto": "<signature>"` (the time, window, ramp and easing it wrote); a
re-plan replaces only tagged keyframes that still match their signature,
so one a person edited stays theirs, and keyframes without the tag are
never touched. The layer keeps what a re-plan reads:
`"autoZoom": { "amount": "subtle" | "normal" | "strong", "pace": "calm" |
"normal" | "brisk", "skip": [[t0, t1], …] }` (skip: source-time spans
left wide). The resource may carry what was measured from its pixels:
`"activity": { "meter": 1, "rate": 10, "events": [[t0, t1, x, y, w, h,
weight], …], "cuts": [t, …], "scrolls": [[t0, t1], …], "ambient":
[[x, y, w, h], …] }` — bursts of local change, instants where most of the
picture changed (a new screen), spans where the content scrolled, and
boxes that kept changing on their own and were left out.

Image effects (rung 24). A layer may carry `"effects": { "blur": 12,
"blurAngle": 45, "glow": 0.6, "glowRadius": 24, "glowThreshold": 0.6,
"vignette": 0.5, "vignetteSoftness": 0.5, "grain": 0.2, "sharpen": 0.5 }`,
each optional, on its own pixels: a Gaussian blur of `blur` canvas px
(directional along `blurAngle` degrees when given), a glow that blurs the
parts brighter than `glowThreshold` over `glowRadius` px and adds them
back at `glow`, a vignette darkening toward the layer's corners, film
grain fresh every frame, and an unsharp-mask sharpen. Blur, glow and
vignette RAMP: a keyframe's `blur`, `glow` or `vignette` wins over the
constant of the same name, like the grade's tracks. A project with any
effect carries `minReaderVersion: 24`.

Colour look-up tables (rung 23). A resource of `"kind": "lut"` is a
`.cube` file in `Resources/` (`"filename": "look.cube"`); a layer's
`adjustments` name it — `{ "lutResourceID": "<uuid>", "lutAmount": 0.8 }`
— and the compositor applies it after saturation, contrast, brightness
and tint, mixed in by `lutAmount` (0…1, default 1). Any `LUT_3D_SIZE`
works; `DOMAIN_MIN`/`MAX` are honoured. A project with a lut resource
carries `minReaderVersion: 23`.

Models (rung 29). A resource of `"kind": "model"` is a glTF 2.0 binary
(`.glb`) in `Resources/`, drawn by a `"kind": "model"` layer as a quad:
the engine renders the model to a texture at the layer's pixel size and
the ordinary machinery does the rest — placement, opacity, transitions,
masks, effects, shadows. `materials` binds a material SLOT (by the name
the file exports) to a colour (a palette name works, so `"@accent"`
re-skins the body with the theme) or to a resource, whose picture is
drawn on that surface, stretched over the slot's own uv layout — a
screenshot on a "Screen" slot, or a screen recording playing on it —
a video binding runs on the layer's clock through the video's trims:
`"materials": { "Body": "@accent", "Screen": { "resourceID": "<uuid>" } }`.
A binding written as an object may also carry a FINISH (rung 32):
`"Body": { "colorHex": "@accent", "metallic": 1, "roughness": 0.12 }`
overrides the file's own factors — `metallic` 0 (dielectric) … 1
(metal), `roughness` 0 (mirror) … 1 (matte) — and whatever the object
leaves out keeps the file's value, so `{ "metallic": 1 }` alone makes
the file's colour chrome; one body is chrome in this project and matte
in the next without a second file. Bare numbers on a slot that shows a
picture as a screen do nothing (that picture is drawn unlit), and
`promo_validate` says so. A project with a finish, or a colour in the
object form, carries `minReaderVersion: 32`.
Prefer the WORD (rung 44): `"Body": { "colorHex": "@accent", "finish":
"brushed" }` names what the surface IS and the engine owns the physics
— the numbers, a clear coat, the grain, what passes through. The words:
`chrome` (polished metal), `brushed` (metal with a grain), `anodized`
(satin metal, a phone's frame), `gloss`, `satin`, `matte` (plastics),
`rubber`, `ceramic` (glazed), `lacquer` (a clear coat over a deep
colour), `paper`, `glass` (clear: what is behind shows through, the
colour tints it, and on a stage the bodies behind it are refracted —
bent, tinted, blurred by `frosted`), `frosted`. `metallic` / `roughness`
beside a word override its two numbers; the colour, the picture and its
tiling stay yours, so a label sits under the lacquer. On a `screen`
slot the word is the coat over the picture — `"Screen": { "resourceID":
"<uuid>", "finish": "glass" }` is what makes a phone read as a phone:
`glass` mirrors the key light and the world in the screen, `frosted`
blurs them, `matte` is an anti-glare sheen.
A word the vocabulary lacks is named by `promo_validate` and the file's
own finish is used. A project with a finish word carries
`minReaderVersion: 44`.
A picture can be WORN by its slot instead of shown on it (rung 38):
`"Body": { "resourceID": "<uuid>", "mode": "surface", "roughness": 0.3,
"repeat": [3, 1] }` makes the picture the slot's colour under the light
and the finish — a label on a vase, a print on a box, a video playing on
a lit, reflective surface — stretched over the slot's uv layout,
`repeat` tiling it across u and v (default `[1, 1]`, once) and `offset`
shifting it in uv units. Where the picture is transparent the slot's
own colour shows, so a decal with alpha sits on the body's paint; a
video binding runs on the layer's clock as it does on a screen. `"mode":
"screen"` (the default) is the display it always was: unlit, fitted
inside the surface with its own proportions. A project wearing a
picture carries `minReaderVersion: 38`.
A slot may also show a COMPOSITION (rung 43): `"Screen": {
"resourceID": "<composition id>" }` and the screen plays that document
on the layer's clock, the way a video-kind layer shows one — a device
whose screen runs a reel of screenshots with its own transitions, a
television in a scene. A composition may no more lead back to itself
through a screen than through a layer, and the reader refuses one that
does. A project with a composition on a slot carries `minReaderVersion:
43`.
`clips` (name and duration) and `boundsRadius` are written at import
and re-derived on every open.
Particles (rung 36). A resource of `"kind": "particles"` carries a
recipe, no file, and a DRAWING layer plays it: `{ "kind": "particles",
"filename": "", "displayName": "Confetti", "addedAt": 0, "particles": {
"anchor": [0.5, 0.1], "extent": [0.6, 0], "burst": 200, "rate": 0,
"direction": 270, "spread": 40, "speed": [0.2, 0.5], "gravity": 0.6,
"drag": 0.6, "size": [0.01, 0.02], "shape": "square", "colors":
["@accent", "FFFFFF", "@edge"], "life": [2, 3] } }`. Lengths are in
canvas heights (resolution independent); `anchor`/`extent` are unit
canvas fractions; `direction` 0 is right and 90 up; `rate` particles per
second from the layer's start (`emitFor` stops it), `burst` all at once;
`life`, `speed`, `size`, `spin` are `[min, max]` each particle draws
from by the `seed`; `gravity` (down), `wind` (right) and `drag` shape the
path, `turbulence` wobbles it; `sizeOverLife` hold|shrink|grow,
`opacityOverLife` hold|fade; `shape` dot|square|streak. Every particle
is a closed-form function of its birth time, so any frame renders alone
and the same on every host. The layer's placement, shifts, opacity and
transitions apply to the whole field. `"preset"` starts from a
ready-made system — confetti, sparks, snow, stars, dust, spray, embers,
bubbles — and every field written beside it wins: `{ "preset": "embers",
"anchor": [0.3, 0.8] }`.
A path can be a ROUTE in the stage (rung 40): a `path` resource with
`"route": { "points": [[x, y, z], …], "curve": "smooth", "closed":
false }`, points in stage radii with its own origin anywhere. A
`motionPath` on a stage MEMBER's keyframe (`{ "pathResourceID":
"<uuid>", "flipped": false, "startAt": 0, "endAt": 1 }`) bends the move
into that keyframe along the route, fitted exactly as a 2D motion path
is — first point onto where the move starts (the previous keyframe's
`stageOffset` and `depth`), last onto where it ends, a closed route at
its own size from the start — so one arc serves any move. The same
`motionPath` inside a keyframe's `camera` flies the camera along the
route between the two orbit eyes the keyframes describe, and the
camera's `target` says where it looks meanwhile: `"center"` (the
default), `"ahead"` (along the route), `{ "member": "<layer id>" }` or
`{ "point": [x, y, z] }`; a target ramps between keyframes like every
value. A stage whose camera has a route or a target frames the shot
itself: it draws a frame with the CANVAS's aspect, a real camera's
picture, and the placement scales that — `"placement": { "mode":
"fill" }` makes it a full-bleed 3D world — where an orbiting camera's
stage is a square cut to its bodies' box. Size such a shot with a
WORD, not a distance: `"framing": "wide" | "medium" | "closeUp"` on a
camera keyframe has the engine solve the distance so the subject — the
member the camera aims at, or the whole stage when it aims at the
centre — fills 45%, 70% or 95% of the frame's short side at that field
of view, so a move between two words keeps it whole. An explicit
`distance` wins; `promo_validate` names any member a move cuts off. A helix that spirals in while looking at the vase is a route
resource, a camera keyframe with that `motionPath` and `{ "member":
"<vase>" }`, and nothing else. A project with a route, a camera route or
a gaze carries `minReaderVersion: 40`.
Particles in a STAGE are a MORPH (rung 39): `"particles": { "colors":
["@accent", "FFFFFF"], "seed": 3, "morph": { "from": "<cube uuid>", "to":
"<word uuid>", "count": 3000, "spread": 1.2, "size": 0.02, "turbulence":
0.15, "stagger": 0.35 } }` samples `count` points on the first body's
surface and, as the member's `progress` keyframe ramps 0 → 1, flings
them out (`spread` and `size` in the bodies' radii, `turbulence` a
wobble, `stagger` how far the points' paces spread — leaders and
laggards, none waiting) and gathers them
on the second body's surface — a cube bursts into points that settle
into a word. The recipe plays on a DRAWING member of the stage the two
bodies are in, with `"progress"` on its keyframes; the bodies themselves
are ordinary members that may live through the whole flight: the first
DISSOLVES, in cells the size of the points, over the first half of the
progress, and the second ASSEMBLES the same way over the second half,
so the bodies need no start or end of their own. Shape the flight with
the progress keyframes — an explosion is a fast eased-out burst to
about 0.45, a slow drift, then an eased-in gather to 1. Every point is
a closed-form function of the progress and the seed. A project with a morph, a member's progress, or a
faced box carries `minReaderVersion: 39`.
A body can be made of PARTS (rung 37) — the 3D counterpart of a
drawing, written by hand the way an SVG is: `"recipe": { "parts": [
{ "slot": "Base", "shape": { "cylinder": { "radius": 0.6, "height":
0.1 } }, "position": [0, -0.5, 0] }, { "slot": "Stem", "shape": {
"lathe": { "profile": [[0.08, 0], [0.06, 0.8], [0.2, 1.0]] } } }, {
"slot": "Plate", "shape": { "box": { "size": [1.2, 0.05, 0.8],
"radius": 0.02 } }, "position": [0, 1.0, 0] } ] }`. Shapes: `box`
(`size` [w, h, d], `radius` rounds the edges; `"faces": true` gives it
six slots, `<slot>/front`, `/back`, `/left`, `/right`, `/top`,
`/bottom`, so every side wears its own picture — rung 39), `sphere`
(`radius`),
`cylinder` (`radius`, `height`), `torus` (`radius`, `tube`), `lathe` (a
`profile` of [radius, height] points turned about Y), `extrude` (a
closed `path` of [x, y] points pulled `depth` along Z, centred);
`segments` rounds the curved ones. Each part is scaled, turned by
`rotation` (degrees about X, Y, Z) and moved by `position`; parts stand
together (no booleans); a part's `slot` (default "Body") takes colour
and finish bindings like any body's. Units are the body's own — the
camera measures in its bounds radius. A project with a parts body
carries `minReaderVersion: 37`.
A model may also be GENERATED (rung 34): a `recipe` in place of a
`filename` — `{ "kind": "model", "filename": "", "recipe": { "text": {
"text": "Hello", "bold": true, "depth": 0.25, "size": 1 } } }` — and the
engine builds the body at load. `{ "device": { "kind": "phone" } }`
(tablet, laptop) is the built-in device body without its file — the
same `Body` and `Screen` slots `promo device` writes, and a `Deck` on
the laptop. Text is the other:
real type
standing in the 3D world, 1 em tall × `size` world units, extruded
`depth` em, centred on its box and facing +Z, with a "Face" slot (front
and back) and a "Side" slot (the walls) that take colour and finish
bindings like any body — chrome letters on a bench under the key light,
turning with a keyed `camera`, standing with the devices in a stage. The
2.5D `depth` and tilt on a caption are the flat compositor's trick and
are legacy; a title that lives in the scene is a text body. A project
with a recipe carries `minReaderVersion: 34`. A model layer's keyframes carry
`"camera": { "yaw": -25, "pitch": 10, "roll": 0, "distance": 4.2,
"fov": 30 }` (distance in units of `boundsRadius`, so one rule fits
every model; at the defaults the bounding sphere fills the frame's
height, and `zoom` 1 on the layer is that frame at canvas height), `"light": { "yaw": 40, "pitch": 50, "intensity": 1 }`
(ambient and rim come from the theme) and `"clip": { "name": "Open",
"time": 0 }` — which of the file's animations plays: `time` scrubs it
(ramping between keyframes like any value); absent, the clip runs on
the layer's own time and loops. Every field is optional and ramps like
any keyframe value.
`placement` and `zoom` measure the model's own box on screen at that
camera (the picture the layer shows is cut to it), so "700 tall,
centred" is the model 700 tall whatever its shape.
The scene's ENVIRONMENT (rung 35) is what every metal mirrors and every
glossy surface sheens: `"compositionSettings": { "environment": {
"preset": "studio", "intensity": 1, "rotation": 0 } }` — `studio` (a
soft box over neutral grey), `sunset` (a low warm sun under a cool sky)
or `night` (a cold moon over a dark floor); `intensity` scales it,
`rotation` turns it about the vertical in degrees. Without one, metals
mirror a synthetic sky and ground and chrome reads dark on a dark
theme. A project with an environment carries `minReaderVersion: 35`.
A file's own normal map and metallic-roughness texture are honoured
(glTF's layout: roughness in G, metallic in B, multiplied into the
factors), so a scanned or generated asset reads as its surface, not its
triangles.
A PICTURE of the world (rung 46): `"environment": { "resourceID":
"<uuid>" }` names an image resource — an equirectangular panorama,
twice as wide as tall — and the bodies mirror that picture instead of
a preset, prefiltered per roughness like the presets are; `intensity`
and `rotation` apply as before, and a preset written beside it is what
shows while the picture cannot be read. An 8-bit panorama gives the
room; `promo_validate` names a picture the project lacks, one that is
not an image, and one far from twice as wide as tall (it is stretched
to fit). A project with a picture of the world carries
`minReaderVersion: 46`.

Stages (rung 30). Layers naming the same `"stage": "hero"` are drawn
together through ONE camera into ONE depth buffer: model members turn
in place by their own `camera.yaw`/`pitch`, image, video, caption and
drawing members become billboards facing the camera, and every member
sits at its keyframes' `depth` — its distance from the stage's origin
along the camera axis in the stage's bounds radii, positive toward the
viewer, 0 when absent — and across it at its keyframes' `stageOffset`,
`[right, up]` in the same radii (rung 31), so two devices stand side
by side; a caption member stands as a billboard at its depth, its
raster keeping the share of the canvas height it would have flat. The
first member (lowest `sortIndex`) owns the
picture: its `camera` and `light` are the stage's, and its placement,
opacity, transitions, masks and effects apply to the whole stage; the
other members' 2D transforms are ignored inside it (`promo validate`
says so). A caption at depth 0 between a phone at +1 and a laptop at -1
is the reason stages exist. Reader version 30. Strict, as every kind before it: an older reader refuses the
file. Reader version 29.

A stage may also be written as ONE LAYER (rung 33): `{ "kind": "stage",
"name": "bench", "keyframes": [ { "camera": …, "light": …, "placement":
… } ], "members": [ … ] }`. The stage layer is what the parent sees — its
placement, opacity, transitions and sort order are the stage's, and the
`camera` and `light` on ITS keyframes are the stage's — and `members`
are the bodies and pictures inside it: ordinary model, image, video,
caption, drawing or composition layers, each keeping the project clock
and carrying its own `depth`, `stageOffset` and turn (`camera` on a
member is that member's own turn). One depth: a member is never itself
a stage and names no `stage`; a stage layer plays no resource of its
own. It draws exactly what the flat form draws — the renderers lower one
to the other — with the stage's ownership written down instead of
falling to whichever member sorts first. This is the canonical form: the
flat form above is read forever but written no more — the app and
`promo_apply` lift it into a stage layer on open, and `promo_validate`
says so. A project with a stage layer carries `minReaderVersion: 33`.
A stage may name what its bodies stand on (rung 45): `"floor": "matte"`
on the stage layer — `none` (the default: nothing, as before), `matte`
(the key light's shadow on the floor and the darkening where a body
touches), `satin`, `glossy`, `mirror` (the same, plus the stage
mirrored in the floor, blurred less and less). The floor is the plane
under the lowest body and shows nothing of its own: what lies beneath
the stage layer shows through, so the table is the project's own
background. The light moves — its `light` keyframes swing the shadow
and the highlights together — and the floor does not; a `sunset` casts
a hard edge, the `studio` a soft one — and the same size shapes the
key's glance on glass and gloss: a soft box's spread, the sun's point. A
project with a floor carries `minReaderVersion: 45`.

`handles` (top level, optional): the author's spellings for ids an
older PromoShot app minted — `{"<minted uuid>": "deck", ...}`. Before
3.0 the app rewrote ids that were not UUIDs when it opened a file
(deterministically, RFC 4122 v5 salted by the project's id) and kept the
spelling here, so `promo inspect` shows `<uuid> … ← deck` and every tool
accepts either form. The apps keep ids as written now and add no new
handles; a file that has them keeps them. Losing the map changes nothing
on screen, so it carries no `minReaderVersion`.

