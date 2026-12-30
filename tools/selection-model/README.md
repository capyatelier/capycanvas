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
| `outline_pictures.py`, `teacher.py` | Outline the subjects with SAM 2.1 |
| `collect.py`, `kept_out.py` | Cuts out the products and lists everything training uses, refusing pictures that show the app's default paintings |
| `train_refiner.py`, `refiner.py`, `refiner-recipe.json` | A helper network that cleans the edges of those outlines |
| `refine_outlines.py`, `labels.py`, `regions.py` | Clean the outlines and mark the places that can't be trusted |
| `draw.py` | Plans, paints with the app's brushes, and labels synthetic drawings |
| `examples.py`, `strokes.py`, `selecting.py`, `edge.py` | Make examples, paint strokes, and pick and trace the answer as the app does |
| `model.py`, `checker.py`, `shrink.py`, `train.py`, `recipe.json` | The network, 4-bit rounding, training and its settings |
| `train_outline.py`, `outline-recipe.json`, `blend.py` | Training of the lasso part, and averaging of trainings |
| `evaluate.py` | Scores a set of weights |
| `scenes/` | Zones, fixed gestures, rules, known misses, and Python check for the three starter paintings |
| `export.py`, `make_look_fixture.py` | Pack weights into the file the app ships, and write the answers its tests expect |
| `weights/` | The weights training starts from, and the trained ones |

## Train it

Needs Linux, Python 3.12 or later, an NVIDIA GPU with 40 GB and about 45 GB of disk.
Run everything from this folder.

```sh
python -m venv venv && venv/bin/pip install -r requirements.txt
venv/bin/python download.py pictures
venv/bin/python outline_pictures.py pictures
venv/bin/python collect.py pictures 8
venv/bin/python train_refiner.py refiner-recipe.json
venv/bin/python refine_outlines.py pictures
venv/bin/python train.py recipe.json
venv/bin/python evaluate.py weights/trained.safetensors result.json
venv/bin/python export.py weights/trained.safetensors weights/trained.bin
```

| Step | Makes | Time on an RTX PRO 6000 |
| --- | --- | --- |
| `outline_pictures.py` | `first-outlines/` in `pictures`, and a list of them | 4 hours |
| `collect.py` | `index.json` there, and a cutout of each product | 5 minutes |
| `train_refiner.py` | `weights/refiner.safetensors` | 50 minutes |
| `refine_outlines.py` | `labels/` in `pictures` | 8 hours |
| `train.py` | `weights/trained.safetensors` | 2 hours |

Both outline steps can be shared between processes or cards: `outline_pictures.py
pictures 0 3` does the first third, `1 3` and `2 3` the others. After a stop, the same
command goes on where it was.

`export.py` without a second name writes the app's file, and
`make_look_fixture.py weights/selection.safetensors` the answers the app's tests
compare it with.

Tests: `venv/bin/python -m unittest discover -s tests`.

### What a second run gives

A close network, not the same one:

- The shipped refiner was trained in several runs without a fixed seed.
- The pictures added for this training were shrunk by another method than `download.py`
  uses. SAM then picks some other subjects in the artworks.
- The order of the pictures decides which examples are drawn, and graphics cards round
  differently.

### Where the shipped network comes from

`weights/selection.safetensors` is the network in the app. It is the average of four
stages of one training by `train.py`: after 2,000 steps, after 6,000 steps, after another
6,000 once the teacher had been asked which proposed areas stand alone, and after 6,000
more, from the average of the first three, with long strokes on whole subjects.
Each stage was best at another kind of picture: about one dab in five was right with some
of them and wrong with others. The average is as good as the best of them on small marks
and on all strokes together. `blend.py` makes it.

That training started from earlier ones, which started from `weights/start.safetensors`.
Those weights came from
[MobileSAM](https://github.com/ChaoningZhang/MobileSAM) through two trainings.
Their scripts are in this folder's history, at `60f7b97ca7` and at the change named
"Paint snapped selections live around the pen". The part that reads the picture and the
lasso part are unchanged from there. Each file of
weights records its recipe and the SHA-256 of the weights and picture list it used.

### The lasso part

`train.py` keeps the lasso part it finds in the weights it starts from. To train a new
one:

```sh
venv/bin/python train_outline.py outline-recipe.json '{ "rough_moves": 0, "result": "weights/unmoved.safetensors" }'
venv/bin/python train_outline.py outline-recipe.json
venv/bin/python blend.py weights/blended.safetensors weights/unmoved.safetensors:0.25 weights/with-outlines.safetensors:0.75
```

Each training takes about 80 minutes. It changes nothing else, so Paint selection gives
the same answers with or without it. The shipped lasso part was trained at
`60f7b97ca7`, on the pictures and outlines of that time.

## Train it on your own pictures

Put your pictures in a folder, and for each subject an outline of the same size in
`labels/` there: a PNG that is white inside the subject and black outside. List them in
`index.json`. `look` is `photo`, `art` or `drawing`.

```json
{
  "cutouts": [],
  "backdrops": [],
  "products": {},
  "pictures": [
    { "file": "knight.jpg", "look": "art", "outlines": [
      { "name": "knight", "whole": null, "beside": [] },
      { "name": "helmet", "whole": "knight", "beside": [] }
    ] }
  ]
}
```

The second outline is a part. It teaches taking the helmet off and putting it back.
`beside` names other subjects in the picture that don't touch this one. Add `"unsure":
true` to an outline that may be only a part of something without an outline.
Then continue from the shipped network:

```sh
venv/bin/python train.py recipe.json '{
  "pictures": "my-pictures",
  "start": "weights/selection.safetensors", "result": "weights/mine.safetensors",
  "steps": 2000, "rate": 0.00004 }'
```

The lasso part stays as it was. To train it on your pictures too:

```sh
venv/bin/python train_outline.py outline-recipe.json '{
  "pictures": "my-pictures", "composed": 0,
  "start": "weights/mine.safetensors", "result": "weights/mine-outlines.safetensors" }'
```

## How it was trained

The network is MobileSAM with inputs for the painted area, two connections that keep
fine edges, and a smaller decoder. Most large layers are rounded to 4 bits, smaller
ones and those that enlarge the picture to 8, and the smallest keep 16 or 32. This
training changes only the part that chooses the pixels, not the part that reads the
picture. In the same run it trains `checker.py`, which marks where an answer's edge is
wrong. The app doesn't use that part yet.

### The right answers

No person drew the outlines used here. They are made in two steps.

1. SAM 2.1 outlines the subject in a box. For the photos added for this training, people
   drew the boxes. In the added artworks SAM finds up to six subjects itself. The boxes
   for earlier pictures are in `sources/subjects.tsv`: around outlines people drew, or
   found by Grounding DINO. An outline is dropped if SAM rates it below 0.75, or if it
   overlaps the one a person drew by less than half.
2. SAM's outlines are 256 pixels wide, too coarse for hair, straps and narrow gaps. The
   refiner looks at the picture again in small windows along the outline and redraws it.
   It learned that from pictures whose edges are exact: products, cutouts and shapes.

A label holds the outline and, next to it, how far each place can be trusted. Places
where the two disagree over a large area, or where a gap may or may not be open, don't
count in training.

### The examples

| Share | Pictures |
| ---: | --- |
| 28 % | Photos |
| 28 % | Artworks |
| 22 % | Drawings painted with the app's own brushes: line art, and figures of flat areas |
| 22 % | Products and cutouts placed on another picture, with new light and shadows, and flat shapes over each other, made by `examples.py` |

The last two kinds are synthetic, and their outlines are exact. In a drawing both a whole
figure and a single area of it can be the subject. All strokes are simulated too.

`draw.py` makes those drawings in three steps: `plan` turns outlined subjects into brush
scenes, `paint` renders them with the app's `gpu-bench`, and `compose` puts the finished
drawings and their labels into `index.json`. When a single area inside a drawing is the
subject, the ink line around it counts for neither side.

| Photos and artworks | Drawings and products | What the stroke has to do |
| ---: | ---: | --- |
| 32 % | 10 % | Select a subject from nothing |
| 8 % | 30 % | Select only a part, such as a head, a hat or one area of a drawing |
| 10 % | 10 % | Add a part to what is selected |
| 13 % | 13 % | Take a part off |
| 9 % | 9 % | Bring back a piece that is missing |
| 9 % | 9 % | Take off what spilled over |
| 19 % | 19 % | Select a subject with open gaps, closed pockets or thin parts |

A small mark could mean a whole subject or only a part of it. So it always has the same
meaning in one kind of picture: in a drawing or a pasted cutout the single area under it,
in a photo or an artwork the whole subject. The other meaning is only taught with a
stroke along the whole length of what it selects.

Such a stroke must not give the answer away either. When whole subjects in photos and
artworks rarely got one, seven in ten of these strokes meant a part, and the network took
a part even when the whole fitted the stroke as well. Now half of the first strokes on
whole subjects in photos and artworks run their whole length too, and about a quarter of
the long ones mean a part. The same goes for the single areas in drawings.

An outline only counts as a whole subject when something says so. The areas that the
teacher proposes in artworks can be a glove or a piece of armor, and clothes, wheels or
the drink in a glass are parts too. In the first trainings they all counted as whole, and
the network learned to select too little: 188 of its 219 wrong choices in the test
pictures were too small. Now the teacher is asked again, with three points inside each
proposed area, whether it sees a steady larger object around it. Without one, the area
counts as whole. On outlines whose meaning is known this keeps 59 of 100 wholes and lets
10 of 100 parts through. All other proposed areas and the parts named above are marked
`unsure` and are only taught as parts.

Nothing in an example may give the answer away, because the app doesn't know it either:

- Of the other strokes a third are long, a third short, and the rest are single dabs, with
  brushes of any size at any place in the subject.
- The square the network sees is chosen without looking at the size of the subject. It can
  lie completely inside the subject, or show it as a few pixels of a large page.
- The network also learns to rate its answers. An answer that covers all of the visible
  part of a subject still gets a low rating when most of the subject lies outside the
  square.

The network sees what the app shows it: a square of the drawing, shrunk or enlarged to
384, 640 or 768 pixels. Its answer is compared at up to 1,024 pixels, so that it
learns finer edges than it sees. `recipe.json` has the shares.

### Finding what the stroke is on

A dab doesn't tell how large the thing under it is. So the app first looks at the whole
drawing, then at a square half as wide around the stroke, and so on down to about 160
pixels. The drawing is shrunk or enlarged to 640 pixels, each square to 384. It takes
the answer that the network rates best. A rating counts less when the outline would move
much with a slightly stricter or looser limit, like SAM 2's stability score: such answers
are often patchy. An answer that runs out of its square, or that changes nothing, counts only
when there is no other. A square whose better answer runs
out on one side is moved that way and looked at again, at most twice. Then it looks at
the found area once more from up close, at up to 768 pixels, for the edges and gaps.
That look doesn't count if it cuts the area off. Squares at least four times as wide as
the network's input are read from a half-size copy of the drawing, which is made once.
On 113 large pictures this changed nothing certain.
`selecting.py` does the same with finished strokes.

### How the lasso part is trained

`train_outline.py` keeps the finished network as it is and trains 120,000 more
weights (0.12 MB in the app) that read its inner layers. For each
pixel of the picture, shrunk to 768 pixels, they answer how likely an outline passes
there. The target is a thin line on the subject's rim, plus the rim of the whole
subject when the example is a part. 35 % of the examples are cutouts, 15 % parts, and
the rest whole subjects in photos and artworks. The average error 14 pixels or
more inside the subject counts 2.5 times as much as the average error that far
outside, to keep out stripes, folds and highlights.

Outlines in photos and artworks can be a pixel or two off. They count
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
photos come from Open Images V7, artworks and backgrounds from PD12M, products from
Amazon Berkeley Objects, and cutouts from Microsoft's Fluent Emoji and Kenney's game art.
[`sources/NOTICES.md`](sources/NOTICES.md) has the credits and licenses.

Two open-weight models helped with the outlines,
[SAM 2.1](https://github.com/facebookresearch/sam2) and
[Grounding DINO](https://github.com/IDEA-Research/GroundingDINO), both Apache 2.0.

`evaluate.py` scores only pictures that no training used. One background, cutout and
earlier picture in twelve is kept out, together with all others by the same maker. The
11,690 photos added for this training were kept apart by picture only. Some are by
people who also took a test photo.

## Scores

### Paint selection

200 subjects in 200 pictures that no training used and that chose nothing. Each of the
last two candidates was scored once; these are the shipped weights. How closely the selection matches the right answer, where 1 is exact, in the
app before and now:

| Selecting from nothing | Subjects | After 1 stroke | After 3 strokes | 1 stroke, large page | 3 strokes, large page |
| --- | ---: | ---: | ---: | ---: | ---: |
| Art | 27 | 0.89 → 0.91 | 0.94 → 0.95 | 0.85 → 0.91 | 0.94 → 0.94 |
| Nature and objects | 73 | 0.91 → 0.92 | 0.96 → 0.96 | 0.88 → 0.90 | 0.95 → 0.95 |
| Photos | 100 | 0.91 → 0.91 | 0.95 → 0.95 | 0.85 → 0.90 | 0.94 → 0.95 |

On a large page the picture lies in the middle of another one, 2.7 times as wide and
as high.

| One correcting stroke | Tries | Fixes most of it | Makes it worse | Fixes most, large page | Makes it worse, large page |
| --- | ---: | ---: | ---: | ---: | ---: |
| Add a missing part | 82 | 96 → 96 % | 0 → 0 % | 96 → 95 % | 0 → 0 % |
| Fill a gap | 200 | 86 → 90 % | 2 → 2 % | 84 → 86 % | 2 → 3 % |
| Take off what spilled over | 199 | 88 → 89 % | 0 → 1 % | 86 → 85 % | 2 → 2 % |
| Take a part off | 82 | 85 → 87 % | 1 → 0 % | 88 → 84 % | 0 → 0 % |

The outline itself is the weakest: in photos, 69 % of it lies where it should after
three strokes. It was 68 % before.

Strokes are simulated: each one is drawn inside the largest remaining mistake, which
needs the right answer. People outlined the photos for Open Images. The other outlines
come from the models above, like those in training. `--set tuning` is what we compare versions on. `--set final` is
scored once, before a network ships.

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
