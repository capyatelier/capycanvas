# Selection model

Paint selection's **Snap to edges** uses a small neural network that runs on the
device. It looks at the picture and at what you painted, and answers one question:
which pixels belong to the thing you painted over. It never makes or changes
pixels, and nothing leaves the device.

This folder holds everything needed to train it again: the scripts, the list of
every training picture, and the weights it starts from.

| File | What it does |
| --- | --- |
| `sources/` | Lists of every picture used, their licenses, and the test pictures' outlines |
| `download.py` | Fetches those pictures |
| `outline_with_teacher.py`, `build_index.py` | Outline the pictures and collect usable ones |
| `examples.py`, `strokes.py`, `selecting.py`, `edge.py` | Make examples, paint strokes, and pick and trace the answer as the app does |
| `model.py`, `shrink.py`, `train.py`, `recipe.json` | The network, 4-bit rounding, training and its settings |
| `evaluate.py` | Scores a set of weights |
| `export.py` | Packs weights into the file the app ships |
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
venv/bin/python evaluate.py weights/trained.safetensors result.json
venv/bin/python export.py weights/trained.safetensors
```

`weights/trained.safetensors` is the new network. The one the app ships is
`weights/selection.safetensors`; its file records the recipe and the SHA-256 of the
weights and picture list it was trained with. A new run comes out close to it, not
identical: graphics cards round differently and each worker draws its own examples.

Tests: `venv/bin/python -m unittest discover -s tests`.

## Train it on your own pictures

Put pictures and black and white outlines of the same size in a folder, and list them
in `index.json` there. `group` is any name, `weight` how often a picture is used.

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
venv/bin/python train.py recipe.json '{
  "pictures": "my-pictures", "mix": { "mine": 1, "composed": 0 },
  "start": "weights/selection.safetensors", "result": "weights/mine.safetensors",
  "steps": 2000, "rate": 0.00004 }'
```

## How it was trained

The starting point is [MobileSAM](https://github.com/ChaoningZhang/MobileSAM), an
open-weight model. We added inputs for the painted area, two connections that keep
fine edges, and a smaller decoder, and rounded the weights to 4 bits.

Strokes are always simulated. Nine pictures in ten are real photos and artwork; the
rest are put together from cutouts.

| Share | Picture | Outline |
| ---: | --- | --- |
| 35 % | A subject in a photo | Drawn by people for Open Images |
| 30 % | A subject in a painting, print or drawing | Made by the models below |
| 25 % | A part of a subject, such as a head or a hat, in any of these pictures | People or models, as above |
| 10 % | One to three cutouts on another picture, with new light, hair or outlines | Exact, from the cutout |

Training strokes add and remove. The examples with a part start from something already
selected: the whole subject, the part alone, or the subject without it. That teaches
taking a head off a figure and putting it back.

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

On the 341 final test pictures, how closely the selection matches the right answer,
where 1 is exact:

| Selecting from nothing | Pictures | After 1 stroke | After 3 strokes |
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
needs the right answer. Outlines of photos were drawn by people for Open Images; the
others were made by the models above. `--set tuning` is what we compared versions on.
`--set final` was scored once, with the shipped weights.

## License

The weights and code are Apache 2.0. `LICENSE-MobileSAM` has the original notice
and what we changed.
