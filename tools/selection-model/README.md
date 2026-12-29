# Selection model

Paint selection's **Snap to edges** uses a small neural network that runs on the
device. It looks at the picture around the pen and at what you painted, and answers one
question: which pixels belong to the thing you painted over. The lasso tools use the same
network to find outlines: a small extra part marks where things in the picture end,
and the line you draw follows those marks. It never makes or changes pixels, and
nothing leaves the device.

This folder holds everything needed to train it again: the scripts, the list of
every training picture, and the weights it starts from.

| File | What it does |
| --- | --- |
| `sources/` | Lists of every picture used, their licenses, and the test pictures' outlines |
| `download.py` | Fetches those pictures |
| `outline_with_teacher.py`, `build_index.py` | Outline the pictures and collect usable ones |
| `examples.py`, `strokes.py`, `selecting.py`, `edge.py` | Make examples, paint strokes, and pick and trace the answer as the app does |
| `model.py`, `shrink.py`, `train.py`, `recipe.json` | The network, 4-bit rounding, training and its settings |
| `close-recipe.json` | Settings for the second training, which looks at pictures up close |
| `train_outline.py`, `outline-recipe.json` | Training of the outline part and its settings |
| `blend.py` | Averages the outline parts of two trainings |
| `evaluate.py` | Scores a set of weights |
| `export.py` | Packs weights into the file the app ships |
| `make_look_fixture.py` | Writes the reference answers used by the Rust renderer tests |
| `weights/` | The weights training starts from, and the trained ones |

## Train it

Needs Linux, Python 3.12, an NVIDIA GPU with 16 GB and about 30 GB of disk. Run
everything from this folder.

```sh
python -m venv venv && venv/bin/pip install -r requirements.txt
venv/bin/python download.py pictures
venv/bin/python outline_with_teacher.py pictures
venv/bin/python build_index.py pictures 8
venv/bin/python train.py recipe.json
venv/bin/python train.py close-recipe.json
venv/bin/python train_outline.py outline-recipe.json '{ "rough_moves": 0, "result": "weights/unmoved.safetensors" }'
venv/bin/python train_outline.py outline-recipe.json
venv/bin/python blend.py weights/unmoved.safetensors weights/with-outlines.safetensors 0.75 weights/blended.safetensors
venv/bin/python evaluate.py weights/blended.safetensors result.json
venv/bin/python export.py weights/blended.safetensors weights/blended.bin
```

The first training makes `weights/trained.safetensors`. The second makes
`weights/close.safetensors` from it: it changes only the part that chooses the pixels,
not the part that reads the picture. `train_outline.py` adds the outline part and
changes nothing else, so Paint selection gives the same answers with or without it. A
new run comes out close to the shipped one, not identical: graphics
cards round differently and each worker draws its own examples.

The network the app ships is `weights/selection.safetensors`. The file records the
recipe of each training and the SHA-256 of the weights and picture list it used. Its
trainings came in another order: the outline part was added before the second training,
which was done in two runs, the first 8,000 steps without flat shapes. No training after
the first changed the part that reads the picture, so the parts still fit. `export.py` without a second name writes the app's file.

Tests: `venv/bin/python -m unittest discover -s tests`.

## Train it on your own pictures

Put your pictures in a folder, and for each subject an outline of the same size: white
inside the subject, black outside. List them in `index.json` there. `group` is any name, `weight` how often a picture is used.

```json
{
  "cutouts": [],
  "backdrops": [],
  "outlined": [
    { "file": "knight.jpg", "mask": "knight-outline.png", "whole": null, "beside": [], "group": "mine", "weight": 1 },
    { "file": "knight.jpg", "mask": "knight-helmet.png", "whole": "knight-outline.png", "beside": [], "group": "mine", "weight": 1 }
  ]
}
```

The second line is a part. It teaches taking the helmet off and putting it back. Then
continue from the shipped network:

```sh
venv/bin/python train.py close-recipe.json '{
  "pictures": "my-pictures", "mix": { "mine": 1 },
  "start": "weights/selection.safetensors", "result": "weights/mine.safetensors",
  "steps": 2000, "rate": 0.00004 }'
```

The result has no outline part, so the lassos would follow colors alone. To add one:

```sh
venv/bin/python train_outline.py outline-recipe.json '{
  "pictures": "my-pictures", "mix": { "mine": 1, "composed": 0 },
  "start": "weights/mine.safetensors", "result": "weights/mine-outlines.safetensors" }'
```

## How it was trained

The starting point is [MobileSAM](https://github.com/ChaoningZhang/MobileSAM), an
open-weight model. We added inputs for the painted area, two connections that keep
fine edges, and a smaller decoder. Most large layers are rounded to 4 bits, smaller
ones and those that enlarge the picture to 8, and the smallest keep 16 or 32.

### The selection part

Strokes are always simulated. The first training shows whole pictures and large
sections of them, 768 pixels wide. The second shows what the app shows: a square around
the stroke, shrunk or enlarged to 256, 384 or 512 pixels. Half of them are about one and
a half times as wide as the subject, most others only a few brush widths, so that a
large subject runs out of them. Some strokes stop halfway, as they do while you paint.

| First | Second | Picture | Outline |
| ---: | ---: | --- | --- |
| 35 % | 30 % | A subject in a photo | Drawn by people for Open Images |
| 30 % | 26 % | A subject in a painting, print or drawing | Made by the models below |
| 25 % | 23 % | A part of a subject, such as a head or a hat, in any of these pictures | People or models, as above |
| 10 % | 9 % | One to three cutouts on another picture, with new light, hair or outlines | Exact, from the cutout |
| | 12 % | Flat shapes over each other, with or without ink lines | Exact |

Training strokes add and remove. Most examples with a part start from something already
selected: the whole subject, the part alone, or the subject without it. That teaches
taking a head off a figure and putting it back. In the others nothing is selected yet
and only the part is wanted.

`examples.py` makes the examples of the second training. The shipped network's first
training used an earlier version of it, which is in this repository's history.

### Looking around the pen

The app never shrinks the whole drawing to fit the network. It starts with a square 16
brush sizes wide around the pen. If the subject or the stroke runs into its border, it
takes a wider one, until the subject fits or the whole drawing is in view. Where the
closer square also looked, its answer counts too, because it saw more detail, and the
more of the wider square it covered, the more it counts.
After a stroke on something larger than about 540 pixels, it looks at the last square once
more, shrunk to 768 pixels instead of 384, for finer edges and gaps.
`selecting.py` does the same with finished strokes.

### The outline part

`train_outline.py` keeps the finished network as it is and trains 120,000 more
weights (0.12 MB in the app) that read its inner layers. For each
pixel of the picture, shrunk to 768 pixels, they answer how likely an outline passes
there. The target is a thin line on the subject's rim, plus the rim of the whole
subject when the example is a part. The pictures are the same, in other shares: 35 %
cutouts, 25 % photos, 25 % paintings and 15 % parts. The average error 14 pixels or
more inside the subject counts 2.5 times as much as the average error that far
outside, to keep out stripes, folds and highlights.

Outlines drawn by people or made by a model are often a pixel or two off. They count
0.15 as much as the exact ones from cutouts. Training can also redraw them first, at
most 3 pixels away (`rough_moves`), so that they separate the colors on both sides
better and stay smooth. The idea of correcting outlines during training is from
[STEAL](https://arxiv.org/abs/1904.07934); the method is our own. It gives finer
lines on sharp edges and slightly worse ones where the edge is soft or drawn loosely.
The shipped part is an average: a quarter from a training that doesn't redraw them,
three quarters from one that does.

When the view rests, the app reads the part of the drawing that is on screen, in the
layers the lasso looks at, and keeps the map. The lasso then looks for the cheapest
path near the pen: along color steps, where the map agrees, and not far from the
hand. Without a map it uses the colors alone.

## Where the pictures come from

Only pictures released by the people who made them, or in the public domain. The
photos come from Open Images V7, paintings, prints and backgrounds from PD12M, and
cutouts from Microsoft's Fluent Emoji and Kenney's game art.
[`sources/NOTICES.md`](sources/NOTICES.md) has the credits and licenses.

Outlines that a person didn't draw come from two open-weight models,
[SAM 2.1](https://github.com/facebookresearch/sam2) and
[Grounding DINO](https://github.com/IDEA-Research/GroundingDINO), both Apache 2.0.

One picture in twelve is kept out of training: all photos under the same author name,
all variants of an emoji and whole packs of game art stay together. `evaluate.py`
scores only pictures from that part.

## Scores

### Paint selection

These are the scores after the first training, on the test list of that time: 341
subjects and parts in 308 pictures. How closely the selection matches the right answer,
where 1 is exact:

| Selecting from nothing | Subjects | After 1 stroke | After 3 strokes |
| --- | ---: | ---: | ---: |
| Art | 95 | 0.92 | 0.95 |
| Nature and objects | 25 | 0.89 | 0.94 |
| Photos | 121 | 0.85 | 0.93 |

| One correcting stroke | Fixes most of it | Makes it worse | Error left after 3 strokes |
| --- | ---: | ---: | ---: |
| Add a missing part | 91 % | 1 % | 3 % |
| Fill a gap | 78 % | 4 % | 6 % |
| Take off what spilled over | 75 % | 2 % | 5 % |
| Take a part off | 61 % | 10 % | 10 % |

Taking a part off is the weakest and the first thing to improve.

Strokes are simulated: each one is drawn inside the largest remaining mistake, which
needs the right answer. The photos' outlines were drawn by people for Open Images,
except those of 33 parts; the rest were made by the models above. `--set tuning` is
what we compare versions on. `--set final` is scored once, before a network ships.

### Lassos

How much of a snapped line lies within 1.5 screen pixels of the right outline, for a
quick and a careful hand:

| Tracing a subject | Pictures | App before | Colors alone, now | With the outline part |
| --- | ---: | ---: | ---: | ---: |
| Drawings and paintings | 100 | 71.9 / 74.4 % | 78.4 / 80.4 % | 89.7 / 91.5 % |
| Photos, outlines drawn by hand | 200 | 71.2 / 74.4 % | 76.0 / 79.1 % | 85.0 / 87.7 % |
| Photos, exact outlines | 400 | 81.7 / 85.3 % | 88.8 / 91.1 % | 95.1 / 96.6 % |

Two targets were missed. With a careful hand, drawings had to reach 92 % and photos
with outlines drawn by hand 88 %.

Zoomed in four times, photos with outlines drawn by hand reach 65 %, against 56 % in
the app before. In 30 of those 197 the line got worse by more than 2 points.

The hand is simulated: it wavers about 5 pixels when quick and 1 pixel when careful.
The pictures were scored once, with the shipped weights, and none were used in
training. They come from research collections, some of which don't allow us to pass
them on, so neither they nor this test's script are in this folder.

## License

The weights and code are Apache 2.0. `LICENSE-MobileSAM` has the original notice
and what we changed.
