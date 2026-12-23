# Working on a photograph: the `photo.*` commands

A person who knows nothing about photography says "make this beautiful", or "ảnh này chỉnh cho
đẹp hơn giúp mình". An agent connected over MCP then does what a careful photographer would do:
look, work out what the picture is about, protect what matters, change little, look again, take
back what was not needed, and explain it in ordinary words. This page is for people who connect
or write such agents and for contributors. The guide for users is in Vietnamese:
[`docs/vi/chinh-anh-bang-loi-noi.md`](vi/chinh-anh-bang-loi-noi.md).

## Who does what

MagicPic does not recognise what a photograph shows, does not judge it, and calls no model and no
network. It measures, keeps notes, carries out and checks. Seeing and taste belong to the agent
(any model that can look at images) and to the person.

| | Done by | Kept apart as |
|---|---|---|
| Measurement | MagicPic: tones, colour, light, detail, face boxes through the document's own profile | `photo.measure`, never stored as an observation |
| Observation | The viewer: "a window on the left lights half the face" | `photo.annotate`, kind `observed` |
| Interpretation | The viewer: "it feels like waiting" | `photo.annotate`, kind `interpretation`, with a confidence |
| Intention | The person | `photo.begin`: `request` in their words, `stated` apart from `assumed` |
| Creative direction | The agent, the choice often the person's | `photo.explore`, `photo.plan` (`intention`) |
| Execution | MagicPic: real layers with masks | `photo.apply`, `photo.revise` |
| Review | Both: measured reasons to look, and a look | `photo.review`, `photo.view` |
| Memory | The person decides | `photo.taste`, only with `agreed`, only in this session, exported on request |

The record is a note in the document. It is saved in `.pcraft` and `.psd`, so another client, on
another day, continues with `photo.status`. It holds decisions and their reasons in a sentence
each, not an agent's train of thought.

There is no beauty score, no ranking and no filter that is applied to every picture. A review
answers "where should I look again?", and a picture can be finished without an edit.

## The way of working

```text
photo.begin     the wish, in the person's words; what they said apart from what is assumed
photo.view      the whole, then close up; seeing.view for tones, masses, shapes, lines, colour
photo.measure   numbers to check an impression
photo.annotate  what was seen, where, and what must be protected
photo.explore   two to six readings on copies, side by side (when more than one is good)
photo.plan      operations with a purpose each, rehearsed on a copy and measured
photo.apply     real layers, all or nothing, one undo step
photo.view      {"show":"compare"}, whole and close up
photo.review    what the numbers say should be looked at again, and questions to answer
photo.revise    only the named operations: weaker, changed, masked, removed, restored
photo.finish    the result in ordinary words; or "noEdit"
doc_save        .pcraft master and a flat copy, then photo.check on the copy opened again
```

A plain request ("crop to a square", "a bit brighter") needs none of this: one ordinary command
on a new layer, a look, an answer.

An agent finds this without this page. The server's `instructions` name the workflow in a few
sentences; the prompts `develop_photo`, `review_photo` and `choose_photos` start it; the resources
`magicpic://photo/{workflow,principles,decisions,masks,genres,phrases}` and `photo.guide {topic}`
give one part at a time: the questions before each kind of decision, what matters in each of 24
genres, what everyday requests usually mean in English and Vietnamese, and how to teach.
`command_list {"filter":"photo."}` gives every parameter.

## Commands

All go through `command_run` in both modes, headless and the running app. `photo.view`,
`photo.explore`, `photo.frames` and `photo.series` arrive as a picture with a JSON note beside it.

| Command | Changes the document | |
|---|---|---|
| `photo.guide` | no | The knowledge above, a topic at a time |
| `photo.begin`, `photo.annotate`, `photo.finish` | the record only, no history step | |
| `photo.status` | no | Where the work stands and what is next |
| `photo.measure` | no | |
| `photo.view` | no | `picture`, `before`, `compare`, `difference`, `mask`, `attention`, `clipping`, `notes`, `plan`; by `element` or `region`, with a labelled `grid` |
| `photo.frames` | no | A few crops with a reason each, never through something protected |
| `photo.explore`, `photo.plan` | the record only | Worked out on a copy |
| `photo.apply`, `photo.revise` | yes, one undo step each | Refuse a picture that changed since; `expectRevision` guards both |
| `photo.mask` | the selection | The same mask expressions as in a plan |
| `photo.review`, `photo.check` | no | |
| `photo.series` | no | How open pictures differ in light and colour, and which stand apart |
| `photo.taste` | no | What a person likes: show, remember, correct, forget, export, import |
| `photo.cleanMetadata` | yes, one undo step | Takes out the place, or all camera data |

Over MCP two tools work on files that are not open (headless mode): `photos_sheet` shows up to 24
pictures of a folder on one sheet, with stable ids, what was measured, and which belong together
(a burst, or nearly the same picture); `photos_select` writes the choice with its reasons to a
new JSON file. Neither moves, rates or deletes a photograph. A save under the name of a file this
session did not write is refused, so an export never takes the place of the original by accident. `doc_save` and `doc_export` take
`metadata: "noLocation" | "none"` for a copy that does not say where it was taken.

## Plans

A plan is data: it can be read, shown to the person, applied again and revised in part.

```json
{
  "intention": "The eye goes to the cup, not to the bright corner",
  "operations": [
    {"id": "corner", "purpose": "The bright table edge pulls the eye out of the picture",
     "kind": "curves", "params": {"points": [[0, 0], [190, 160], [255, 225]]},
     "mask": {"gradient": {"from": [600, 0], "to": [380, 200]}}},
    {"id": "foam", "purpose": "The coffee itself a little warmer and lighter",
     "kind": "exposure", "params": {"exposure": 0.25},
     "mask": {"element": "coffee", "feather": "1%"}, "target": "coffee"}
  ]
}
```

- `kind` and `params` are the ones of the existing commands (`layer.newAdjustmentLayer.<kind>`, a
  `filter.*` as a smart filter, `paint.remove` for a repair on its own layer, `image.crop` with the
  pixels kept, or `commands` for anything else). There is no second set of adjustments.
- A plan is checked by running it on a copy. A wrong parameter, a mask that selects nothing or a
  curve given in 0..1 instead of 0..255 is refused there, with the operation named.
- `photo.apply` puts the layers above the picture. If a step fails, the document is as it was.
- `photo.revise` finds the plan's layers by their ids. A layer a person changed by hand since is
  not overwritten unless `overwrite` says so, and `untouched` lists what was left alone.
- A filter is a merged copy of what lies below it. When an operation below one changes,
  `photo.revise` makes the filter again at its place with its mask and strength, in every plan. A
  filter changed by hand is left alone, and the reply warns that it still shows the older picture. A
  change made by hand below a filter does not show through it until the next revision below it.
- Places are kept in the coordinates of the original photograph, so elements and masks stay where
  they belong after a plan's crop, straightened or not. A straight crop can be changed or taken back
  with `photo.revise`, in a call of its own; masks and filters made on the cropped canvas are then
  worked out on the whole one. A straightened one goes with `edit.undo`.
- A canvas turned, flipped, resized or cropped outside a plan is not followed. It is noticed by its
  size and by a coarse sampling of the picture, and recorded places are refused on it rather than
  used in the wrong spot.
- Undo and redo work as for any edit; the record notices and says `gone` or `applied`. If the record
  can't be written, the edit is rolled back too.

## Masks

A mask is an expression, not a painted picture:

```json
{"all": [{"ellipse": [820, 400, 600, 800], "feather": "4%"}, {"light": [10, 60], "falloff": 15}]}
{"subtract": [{"sky": true}, {"element": "tower", "grow": 4}], "refine": "1%"}
```

Shapes, strokes, gradients, ranges of tone or colour, recorded elements, the selection, a channel
or another layer's mask, joined with `all`, `any` and `subtract`, then `grow`, `refine`, `invert`,
`feather` and `density`. Tones and colours are read from the picture without the layers of any
plan, so a revision of an exposure does not move a mask, and the mask looked at is the mask used. `subject` and `sky` are guesses from
contrast and colour, not recognition; the reply says so, and `photo.view {"show":"mask"}` shows
what was selected. Given a `target`, the reply says how much falls outside it.

## Reviews

`photo.review` compares the picture with the one before the plan, through the document's profile,
and lists findings such as lost highlights, skin that lost its texture, warmth that was to be
kept, halos at a mask's edge, or an edit that can hardly be seen. Each has its evidence, a place
and something to consider. What the person accepted in `photo.begin` (`accept: ["silhouette"]`) is
reported as `accepted`, not as a fault. `couldGo` names operations whose removal would hardly
show.

Differences are given in published units (L*, and ΔE as the plain CIE 1976 distance in L\*a\*b\*).
How much is too much was judged by looking at photographs; `crates/engine/src/photo/review.rs` says how. A finding can be wrong. An empty list does
not make a good picture.

`photo.finish` with `delivered` is refused when no picture of the final state was delivered to the
agent, and a verdict is refused in the same case. That proves that a picture was sent, not that
it was understood.

## An agent that can't see

`photo.begin {"vision": false}`: nothing can be recorded as `observed` without naming the
measurement it rests on, verdicts are refused, and `photo.guide {"topic":"withoutVision"}` says
how to go on honestly: ask the person what the picture shows, prefer one or two mild global
operations, and leave the judgement to them.

## Privacy

Nothing leaves the machine through these commands. No thumbnails are written to disk, no faces are
stored or compared (the detector gives a box and a score), and the taste profile lives in the
session's memory unless the person exports it. What an MCP client does with the pictures it asked
for is up to that client: a cloud model sees them.

`noLocation` takes out the position from EXIF and XMP under any writer's prefix, the place names of
IPTC and Photoshop (city, sublocation, region, country), and text entries that name a place. What
can't be parsed is dropped, not kept. It does not read captions or look into the picture: a street
sign or a sentence in the description stays. Placed originals (smart objects) are whole files with
data of their own; a layered copy with them in it is refused, and a flat copy does not contain
them. A copy with something left out never replaces a file.

## Runs with real photographs

The tests use painted pictures and written observations, because a test can't see. These runs were
made by hand over MCP (`magicpic-cli mcp`, 22 December 2026): an agent that can see images was
the viewer, and looked at every picture named here. That is one viewer's judgement on a few
photographs, not evidence that people prefer the results; for that see
[`photographic-intelligence-evaluation.md`](photographic-intelligence-evaluation.md). The
photographs are samples of the scikit-image project, about 0.3 megapixels each.

**A cup of coffee, "Làm ảnh này đẹp lên giúp mình" (make this beautiful for me).** The orange
wood was as loud as the red cup. The plan calmed the wood, darkened its far corner and opened the
coffee's surface: three adjustment layers, each with its own mask. On looking again the wood had gone
grey and the coffee a little yellow, which no number had said. `photo.revise` took those two to
55 % and 80 %. The person got a `.pcraft` with the untouched photograph below, and a JPEG that was
opened again and compared.

**A rocket at dusk, "make this beautiful".** `photo.explore` compared the photograph with an
obvious edit: open shadows, stronger colour. The review reported that the darkness that was to be
kept had been opened, that the colours had moved and that the picture was far from the original;
to the eye, dusk had become afternoon. It was finished with `noEdit` and a sentence why.

**A tower above a lake, three directions.** Quiet haze, the tower's craft, and black and white
gave three visibly different pictures of one photograph, all three non-destructive.

**A portrait.** Used for looking, framing and masks only; the person in it was not retouched.

What these runs changed in the program:

- The glow of a box-shaped mask on the plain sky was plain to see and not reported. The detector
  was rewritten, and fourteen kinds of edit on six photographs were compared to set its limit.
- A soft curve on a face was called smoothed skin, black and white was called far from the
  original, and JPEG noise was called a wrong profile. All three were false alarms.
- `{"sky": true}` took in the lake, and `{"subject": true}` left out a helmet. Both now say that
  they are guesses.

## Speed

Measured over MCP on 22 December 2026 with a release build, four cores and 16 GB, on a 24-megapixel
JPEG (a small photograph enlarged, with noise added). One run each; expect other numbers elsewhere.

| Step | Seconds |
|---|---|
| Open the JPEG | 0.30 |
| `photo.begin` (with its measurements) | 0.61 |
| `photo.view`, 1024 px, and a region at full size | 0.10, 0.03 |
| `photo.measure` | 0.79 |
| `photo.plan`: three operations, two masks, one refined | 7.2 |
| `photo.apply` of that plan | 5.2 |
| `photo.view {"show":"compare"}` | 0.26 |
| `photo.review` | 1.6 |
| `photo.revise` of a strength | 1.1 |
| `photo.explore`, three directions | 12.8 |
| `photos_sheet`, twelve 24-megapixel files, first time and again | 5.7, 0.09 |

The process held 1.6 GB at most. Working out a mask at full size, above all with `refine`, is most
of a plan. Making a filter layer again after a change below it costs what the filter costs.

## Structure

| Where | What |
|---|---|
| `crates/algo/src/photo.rs` | The measurements: pure functions on linear or Lab pixels, no document |
| `crates/engine/src/photo/` | The commands. `record` (the versioned note), `look` (measure), `view`, `mask`, `plan` (explore, plan, apply, revise), `review` (review, check, finish), `frames`, `series`, `cull`, `taste`, `private`, `guide` |
| `crates/automation/src/photos.rs`, `src/server/photo.rs` | Contact sheets and selections; pictures as MCP images, resources, prompts |

It sits on what was there: adjustment layers, smart filters, `paint.remove`, the selection
algorithms, `seeing.*` views, checkpoints and the MCP guards of
[Guarded and atomic edits](mcp.md#guarded-and-atomic-edits).
