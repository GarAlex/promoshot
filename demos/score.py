"""Score a project against a demo's rubric: how close in SENSE it is to
the reference. Structural, not pixel: canvas, length, the mix of layer
kinds, the features the prompt implied, and the words on screen.

    python3 score.py <demo dir> <project dir> [--json]
"""
import json, os, re, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from features import features, kinds, phrases, words, duration_of  # noqa: E402

# A feature counts only when the PROMPT asked for it, by these words: the
# rubric comes from the reference, which uses whatever its author liked,
# and a fresh agent is judged on the brief, not on the author's taste.
ASKED = {
    "chromaKey": ("green screen", "key out", "keyed", "chroma"),
    "lut": (".cube", "lut", "look"),
    "chapters": ("chapter",),
    "markers": ("marker", "chapter"),
    "audioEffects": ("level", "normalize", "compress", "loudness"),
    "composition": ("built once", "placed three times", "reusable", "composition"),
    "effects": ("blur", "glow", "vignette", "grain", "sharpen", "smear"),
    "mask": ("spotlight", "mask", "window", "visible only inside"),
    "videoMatte": ("matte",),
    "build": ("build", "step"),
    "drawOn": ("draw on", "drawn on", "as if by pen", "draws itself"),
    "layerAnchors": ("anchor",),
    "maskInverted": ("punch", "invert", "cut out"),
    "viewport": ("zoom in on", "view inside", "the view", "viewport", "moves to"),
    "motionPath": ("curved path", "path", "flying", "climbs"),
    "sprite": ("sprite",),
    "gradient": ("gradient",),
    "reveal": ("typewriter", "word by word", "word-by-word", "karaoke", "letter by letter", "reveal", "typed"),
    "blendModes": ("screen blend", "multipl", "added on top", "blend"),
    "swaps": ("swap", "replace", "in turn", "push", "crossfade", "deck", "before-and-after", "before and after"),
    "transitions": ("transition", "push", "wipe", "crossfade", "dissolve", "slide"),
    "timingAnchors": ("starts half a second before", "retrimmed", "pinned", "follows it"),
    "mediaCuts": ("speed", "slow", "half-speed", "double-speed"),
    "narration": ("narrat", "voice", "synthesize", "spoken", "speak"),
    "motionBlur": ("motion blur", "whip", "smear", "blurrier"),
    "grade": ("black and white", "sepia", "duotone", "desaturat", "grade", "look", "flat"),
    # cutting to music (rung 49)
    "beatClock": ("on the beat", "to the beat", "tempo", "bpm", "beat"),
    "measuredClock": ("swap the track", "swap the song", "another track", "measure"),
    "musicalTime": ("on the beat", "beats", "bar"),
    "sequence": ("back to back", "one after another", "sequence"),
    "beatCuts": ("on the beat", "every two beats", "every beat"),
    "after": ("right after", "straight after", "follows the last"),
    "pulse": ("punch", "pulse", "pump"),
    "flash": ("flash",),
    "shake": ("shake", "kick"),
    "provenance": ("credit", "licen", "provenance", "where it came from"),
}

def asked_for(key, prompt):
    words = ASKED.get(key)
    if words is None:
        return True
    p = prompt.lower()
    return any(w in p for w in words)

def score_creative(rubric, meta, project):
    """A goal, not a recipe: valid, rendered, in the asked length, uses
    what it was given, and reaches for the vocabulary on its own."""
    checks = []
    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": detail})
    promo = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), 'target', 'release', 'promo')
    valid = True
    if os.path.exists(promo):
        import subprocess
        r = subprocess.run([promo, 'validate', project], capture_output=True, text=True)
        valid = r.returncode == 0
    check("valid", valid, "promo validate")
    # Exports live BESIDE the project: `<Name> Exports/` next to `<Name>.promo`.
    stem = os.path.basename(project.rstrip('/'))
    stem = stem[:-6] if stem.endswith('.promo') else stem
    exports = os.path.join(os.path.dirname(project.rstrip('/')), f"{stem} Exports")
    rendered = os.path.isdir(exports) and any(f.endswith('.mp4') for f in os.listdir(exports))
    check("rendered", rendered, "an mp4 beside the project")
    layers = meta.get('layers', [])
    dur = length(meta, project)
    lo, hi = rubric.get('duration', [0, 1e9])
    check("length", lo <= dur <= hi, f"{dur:.1f}s, asked {lo}–{hi}s")
    used_files = {r.get('filename') for r in meta.get('resources', [])}
    for f in rubric.get('must_use', []):
        check(f"uses:{f}", f in used_files, "referenced by a resource" if f in used_files else "not used")
    f = features(meta)
    used = [k for k, v in f.items() if k != 'placement' and (v is True or (isinstance(v, (int, list)) and not isinstance(v, bool) and v))]
    check("vocabulary", len(used) >= 3, f"{len(used)} features: {', '.join(used) or 'none'}")
    check("words", len(phrases(meta)) >= 1, f"{len(phrases(meta))} captions")
    check("layers", len(layers) >= 3, f"{len(layers)} layers")
    passed = sum(1 for c in checks if c['ok'])
    return {"template": rubric['template'], "kind": "creative", "score": round(100 * passed / max(1, len(checks))),
            "passed": passed, "total": len(checks), "checks": checks, "used": used,
            "duration": round(dur, 1), "layers": len(layers), "captions": phrases(meta)}

def length(meta, project):
    """The piece's length in seconds. A musical value ({"bar": 16}) has no
    seconds in the file until promo resolves it, so when the file states
    no videoDuration, promo validate's resolved times stand in."""
    if meta.get('videoDuration'):
        return meta['videoDuration']
    promo = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), 'target', 'release', 'promo')
    resolved = {}
    if os.path.exists(promo):
        import subprocess
        try:
            r = subprocess.run([promo, 'validate', project, '--json'], capture_output=True, text=True)
            resolved = {e['at']: e['seconds'] for e in json.loads(r.stdout).get('resolvedTimes', [])}
        except Exception:
            resolved = {}
    def sec(l, field):
        v = resolved.get(f"layers[{l.get('id')}].{field}", l.get(field))
        return v if isinstance(v, (int, float)) and not isinstance(v, bool) else 0.0
    return max((sec(l, 'startTime') + sec(l, 'duration') for l in meta.get('layers', [])), default=0) or duration_of(meta)

def on_beat(spec, project):
    """Cuts on the beat, judged from the agent's OWN video (the newest mp4
    in `<Name> Exports/`): the cuts found in its picture against the beats
    promo measures in the song — the project's timing is never read."""
    stem = os.path.basename(project.rstrip('/'))
    stem = stem[:-6] if stem.endswith('.promo') else stem
    exports = os.path.join(os.path.dirname(project.rstrip('/')), f"{stem} Exports")
    videos = sorted((os.path.join(exports, f) for f in os.listdir(exports) if f.endswith('.mp4')),
                    key=os.path.getmtime) if os.path.isdir(exports) else []
    if not videos:
        return False, "no video beside the project"
    here = os.path.dirname(os.path.abspath(__file__))
    song = next((p for p in (os.path.join(project, 'Resources', spec['song']),
                             os.path.join(here, '_media', spec['song'])) if os.path.exists(p)), None)
    if not song:
        return False, f"no {spec['song']}"
    from beat_cuts import measure
    try:
        m = measure(videos[-1], song)
    except Exception as e:
        return False, f"could not measure: {e}"
    n, on = len(m['cuts']), m['on_beat']
    ok = n >= spec.get('minCuts', 8) and on >= spec.get('share', 0.9) * n
    off = [f"{r['time']}s ({r['error_ms']:+.0f} ms)" for r in m['cuts'] if not r['on']][:4]
    return ok, f"{on} of {n} cuts in {os.path.basename(videos[-1])} within a frame of a beat" + \
        (f"; off: {', '.join(off)}" if off else "")

def score(demo, project):
    rubric = json.load(open(os.path.join(demo, 'rubric.json')))
    meta = json.load(open(os.path.join(project, 'metadata.json')))
    if rubric.get('kind') == 'creative':
        return score_creative(rubric, meta, project)
    prompt_path = os.path.join(demo, 'prompt.md')
    prompt = open(prompt_path).read() if os.path.exists(prompt_path) else ''
    checks = []
    def check(name, ok, detail=""):
        checks.append({"check": name, "ok": bool(ok), "detail": detail})
    cs = meta.get('compositionSettings', {})
    got_canvas = [cs.get('canvasWidth'), cs.get('canvasHeight')]
    want_canvas = rubric['canvas']
    same_aspect = all(got_canvas) and all(want_canvas) and \
        abs(got_canvas[0] / got_canvas[1] - want_canvas[0] / want_canvas[1]) < 0.02
    # The canvas counts when the brief named one ("1440 by 900", "vertical").
    names_size = bool(re.search(r'\b\d{3,4}\s*(by|×|x)\s*\d{3,4}\b|\bvertical\b|\bportrait\b', prompt.lower()))
    if names_size:
        check("canvas", got_canvas == want_canvas or same_aspect, f"{got_canvas} vs {want_canvas}")
    layers = meta.get('layers', [])
    dur = length(meta, project)
    want = rubric['duration'] or 0
    check("duration", want and abs(dur - want) <= max(0.25 * want, 1.0), f"{dur:.1f}s vs {want:.1f}s")
    got_kinds, want_kinds = kinds(meta), rubric['kinds']
    for kind, n in want_kinds.items():
        g = got_kinds.get(kind, 0)
        # Present, and not wildly fewer: more layers than the reference is a
        # different construction, not a missing one.
        check(f"kind:{kind}", g > 0 and g >= (n + 1) // 2, f"{g} vs {n}")
    got_f, want_f = features(meta), rubric['features']
    for key, wanted in want_f.items():
        if key == 'placement':
            continue  # a way of positioning, not something a prompt asks for
        if not asked_for(key, prompt):
            continue  # the reference's taste, not the brief
        if isinstance(wanted, list):
            if wanted:
                check(f"feature:{key}", set(wanted) <= set(got_f.get(key, [])), f"{got_f.get(key)} vs {wanted}")
        elif isinstance(wanted, bool):
            if wanted:
                check(f"feature:{key}", got_f.get(key), f"{got_f.get(key)}")
        elif isinstance(wanted, int):
            if wanted:
                g = got_f.get(key, 0)
                check(f"feature:{key}", g >= max(1, wanted - 1), f"{g} vs {wanted}")
    want_phr = rubric['phrases']
    if want_phr:
        got_words = set(w for t in phrases(meta) for w in words(t))
        hit = 0
        for t in want_phr:
            ws = [w for w in words(t) if len(w) > 3]
            if ws and sum(1 for w in ws if w in got_words) / len(ws) >= 0.4:
                hit += 1
        check("phrases", hit >= max(1, len(want_phr) // 2), f"{hit} of {len(want_phr)} lines recognisable")
    if rubric.get('onBeat'):
        ok, detail = on_beat(rubric['onBeat'], project)
        check("onBeat", ok, detail)
    passed = sum(1 for c in checks if c['ok'])
    return {"template": rubric['template'], "score": round(100 * passed / max(1, len(checks))),
            "passed": passed, "total": len(checks), "checks": checks}

if __name__ == '__main__':
    result = score(sys.argv[1], sys.argv[2])
    if '--json' in sys.argv:
        print(json.dumps(result, indent=1))
    else:
        print(f"{result['template']}: {result['score']}% ({result['passed']}/{result['total']})")
        for c in result['checks']:
            print(f"  {'ok ' if c['ok'] else 'MISS'} {c['check']:22s} {c['detail']}")
