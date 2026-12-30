# Recipe: a pastel fantasy night

The look of the November 2026 fantasy edits: a blue, violet and pink grade ("huyền ảo, tím xanh
hồng"), a starfield that fades out above the roofline with a violet glow on each star, a few
tapered four-point stars, and bokeh only in the lower half. Before these commands it took about
70 raw steps per photo (a gradient painted in Multiply to fade the stars, a duplicated, blurred
and colourised glow layer, a Color-mode gradient at 35 % and a hue shift). Now each element is
one command, and one `actions_play` call applies the whole look to several photos.

Every element lands on its own layer: the grade is an adjustment layer and the rest are Screen
layers. The person can still change, hide or delete any part.

## The steps, and what each parameter does

1. **Grade:** `layer.newAdjustmentLayer.colorLookup {"lut": "fantasyPastel"}`. It gives blue
   shadows, violet midtones and pink highlights, and pushes reds and yellows toward magenta, so
   lamps and skin stay warm without going orange. Then `layer.setProps {"opacity": 0.8}` softens
   it. (`dreamy` is the stronger, darker variant.)
2. **Starfield:** `filter.render.starfield`, on a new Screen layer.
   - `falloff: {"from": [x, roofY], "to": [x, topY]}`: full on the roofline, gone at `topY`.
     "Stars fade out above the rooftop" is this one parameter.
   - `glow: 0.6, glowColor: "#d58cff"`: a soft violet halo on every star, in place of the
     hand-made glow layer (duplicate, blur 7, Levels 0-45, Colorize hue 290).
   - `avoidBright: 0.6`: no stars where the sky is bright. A starfield in Screen mode over a
     near-white overcast sky shows nothing; this dims those stars and then leaves them out. For a
     bright sky, darken it first (a Curves or Levels adjustment layer below), or raise
     `brightness`.
   - `seed` makes it reproducible: the same seed gives the same sky.
3. **Twinkle stars:** `filter.render.starburst` with `rays: 4` and `taper: 0.9`, for long rays
   that narrow to nothing. `points` places each star (`x`, `y`, `size`), and they differ per
   photo.
4. **Bokeh:** `filter.render.bokeh` with `falloff: {"from": [x, bottom], "to": [x, middle]}`, so
   only the lower half has discs. Pastel `colors`, low `opacity`.
5. Optional **sparkle:** `filter.render.lensFlare {"ghosts": false, "halo": false}` draws only the
   core and its streaks, without the reflection discs or the big ring. It is a filter on the
   active layer's pixels, so run it on a black layer set to Screen (`layer.new.layer`,
   `edit.fill {"contents": "black"}`, `layer.setProps {"blend": "screen"}`).

Before choosing the numbers, look at the photo: `render_preview`, and `doc_histogram` for how
bright the sky is. Afterwards look again.

## Several photos in one call

Open the photos in the app (`magicpic-app`'s `doc_open`, one per photo) and note each `index`.
Then call `actions_play` with the steps once and `overrides` for what differs per photo. Here that
is the roofline (the falloff of step 1), the star positions (step 2) and the bokeh line (step 3).
`step` is the 0-based position in `steps`, and an override replaces those top-level params of that
step for that document only.

<!-- recipe: used by crates/automation/tests/it/seeing.rs, keep it valid JSON -->
```json
{
  "documents": [0, 1],
  "steps": [
    {"id": "layer.newAdjustmentLayer.colorLookup", "params": {"lut": "fantasyPastel"}},
    {"id": "filter.render.starfield", "params": {"density": 2500, "sizeRange": [0.4, 2.0], "glow": 0.6, "glowColor": "#d58cff", "avoidBright": 0.6, "seed": 7, "falloff": {"from": [0, 420], "to": [0, 60]}}},
    {"id": "filter.render.starburst", "params": {"rays": 4, "taper": 0.9, "glow": 0.6, "color": "#fff4ff", "points": [{"x": 300, "y": 140, "size": 4}]}},
    {"id": "filter.render.bokeh", "params": {"count": 60, "colors": ["#ffc8f0", "#c8b4ff", "#a0c8ff"], "opacity": 0.3, "seed": 3, "falloff": {"from": [0, 1060], "to": [0, 560]}}},
    {"id": "layer.select", "params": {"name": "Color Lookup 1"}},
    {"id": "layer.setProps", "params": {"opacity": 0.8}}
  ],
  "overrides": [
    {"document": 0, "step": 2, "params": {"points": [{"x": 310, "y": 150, "size": 5}, {"x": 1220, "y": 95, "size": 3}, {"x": 860, "y": 210, "size": 2.5}]}},
    {"document": 1, "step": 1, "params": {"falloff": {"from": [0, 520], "to": [0, 120]}}},
    {"document": 1, "step": 2, "params": {"points": [{"x": 640, "y": 120, "size": 4}, {"x": 1400, "y": 260, "size": 3}]}},
    {"document": 1, "step": 3, "params": {"falloff": {"from": [0, 1200], "to": [0, 640]}}}
  ]
}
```

Each photo is one transaction by default (`atomic`): a step that fails rolls that photo back, and
the other photos still run. The reply lists each photo's `revision` and result. Pass `document`
references as `{"id": n}` instead of indexes when tabs may move meanwhile.

## Checking it

- `render_preview {"document": 0}` shows the result, and `render_preview {"layer": <id>, "solo":
  true}` shows one element alone (the starfield, say) without changing anything.
- `doc_inspect` lists the new layers. The Color Lookup layer reports `lut: "fantasyPastel"`.
- To try other numbers, `edit.undo` once per step, or close the photo with `doc_close {"discard":
  true}` and open it again.
