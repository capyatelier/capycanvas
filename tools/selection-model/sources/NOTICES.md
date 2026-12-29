# Pictures and outlines

The lists in this folder name every picture that training and `evaluate.py` use. The
pictures are not in this repository. `download.py` fetches them from the addresses
below and keeps license files next to them. If you share the pictures, or images
made from them such as contact sheets, keep these credits with them.

## `openimages.tsv`

Photos and outlines from
[Open Images V7](https://storage.googleapis.com/openimages/web/index.html).

- Each photo is by the author named in its row, under
  [CC BY 2.0](https://creativecommons.org/licenses/by/2.0/). `page` is the photo's
  own page. Photos larger than 1,024 px are made smaller.
- Outlines are by Google LLC, under
  [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Changed: made black and
  white and resized to the photo. Training uses the boxes around them, and only checks
  its own outlines against these.
- Google asks users to check each photo's license for themselves and gives no
  warranty.

## `pd12m.tsv`

Pictures from [PD12M](https://huggingface.co/datasets/Spawning/PD12M) by Spawning.
The list is an extract of its data, under
[CDLA-Permissive-2.0](LICENSE-CDLA-Permissive-2.0). `license` is what PD12M records
for the picture: a [CC0](https://creativecommons.org/publicdomain/zero/1.0/)
dedication or a
[Public Domain Mark](https://creativecommons.org/publicdomain/mark/1.0/). PD12M names
the collection a picture comes from, but not its maker or its original page.

## `products.tsv`

Product photos from
[Amazon Berkeley Objects](https://amazon-berkeley-objects.s3.amazonaws.com/index.html),
under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

- Credit for the images: Amazon.com.
- Credit for the dataset: Matthieu Guillaumin, Thomas Dideriksen, Kenan Deng, Himanshu
  Arora, Jasmine Collins (UC Berkeley) and Jitendra Malik (UC Berkeley).
- Changed: made smaller, cut out of the white background and placed on other pictures
  with new light and shadows.

## `cutouts.tsv`

- `fluent`: [Fluent Emoji](https://github.com/microsoft/fluentui-emoji), Copyright
  (c) Microsoft Corporation, MIT License.
- `kenney`: game art by [Kenney](https://kenney.nl), CC0, from the copy at
  [eturner58/game-assets](https://github.com/eturner58/game-assets).

## `subjects.tsv`

Where the subjects are in the pictures of the trainings before this one: the corners of
each box and the size of the grid they were measured on. `looks` is how many times SAM 2.1
looked at each subject. Some boxes were measured around Open Images' outlines, by Google
LLC, under CC BY 4.0. Grounding DINO and SAM 2.1 found the others.

## `test.tsv` and `test-outlines/`

The pictures `evaluate.py` scores, all from the lists above and none used in training.
`test-outlines/` holds the outlines SAM 2.1 and Grounding DINO made for them, so
that scores can be compared.
