import csv
import io
import json
import shutil
import sys
import urllib.request
import zipfile
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import ExifTags, Image, ImageOps

from sources import ARTWORKS, CUTOUTS, PHOTOS, PRODUCTS, outlines, picture, records

LONGEST, QUALITY = 1024, 92
PHOTO = "https://open-images-dataset.s3.amazonaws.com/{split}/{id}.jpg"
OUTLINES = "https://storage.googleapis.com/openimages/v5/{split}-masks/{split}-masks-{first}.zip"
BOXES = "https://storage.googleapis.com/openimages/v5/train-annotations-object-segmentation.csv"
BOX_SIDES = "BoxXMin", "BoxYMin", "BoxXMax", "BoxYMax"
PRODUCT = "https://amazon-berkeley-objects.s3.amazonaws.com/images/original/{download}"
ARTWORK = "https://pd12m.s3.us-west-2.amazonaws.com/images/{download}"
PACKS = {
    "fluent": "https://codeload.github.com/microsoft/fluentui-emoji/zip/1ffb34c752ecf5d402f04cfb4b392c77f57c54bc",
    "kenney": "https://codeload.github.com/eturner58/game-assets/zip/c77e7c241d98d212c1b4d82bb395fc1307e94db5",
}


def save(path, write):
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(path.name + ".partial")
    write(partial)
    partial.rename(path)


def fetch(path, url):
    if path.exists():
        return
    with urllib.request.urlopen(url, timeout=60) as answer:

        def write(partial):
            with partial.open("wb") as file:
                shutil.copyfileobj(answer, file)

        save(path, write)


def fetch_picture(job):
    path, url = job
    if path.exists():
        return None
    try:
        with urllib.request.urlopen(url, timeout=60) as answer:
            content = answer.read()
        image = Image.open(io.BytesIO(content))
        if image.format == "JPEG" and image.mode == "RGB" and max(image.size) <= LONGEST and image.getexif().get(ExifTags.Base.Orientation, 1) == 1:
            save(path, lambda partial: partial.write_bytes(content))
            return None
        image = ImageOps.exif_transpose(image).convert("RGB")
    except OSError as problem:
        return f"{url} {problem}"
    image.thumbnail((LONGEST, LONGEST), Image.Resampling.LANCZOS)
    save(path, lambda partial: image.save(partial, "JPEG", quality=QUALITY))


def fetch_product(job):
    try:
        fetch(*job)
    except OSError as problem:
        return f"{job[1]} {problem}"


def fetch_all(fetch_one, source, address, folder):
    jobs = [(folder / picture(source, record), address.format(**record)) for record in records(source)]
    with ThreadPoolExecutor(8) as pool:
        missing = [problem for problem in pool.map(fetch_one, jobs) if problem]
    if missing:
        sys.exit("\n".join([f"{len(missing)} of {len(jobs)} {source} pictures are missing. Run this again to fetch them.", *missing]))


def fetch_outlines(folder):
    wanted = defaultdict(list)
    for record in records(PHOTOS):
        wanted[record["split"], record["id"][0]].append(record)
    for (split, first), photos in sorted(wanted.items()):
        archive = folder / "downloads" / f"{split}-masks-{first}.zip"
        fetch(archive, OUTLINES.format(split=split, first=first))
        with zipfile.ZipFile(archive) as masks:
            for photo in photos:
                size = Image.open(folder / picture(PHOTOS, photo)).size
                for outline in outlines(photo):
                    mask = Image.open(io.BytesIO(masks.read(outline["name"]))).convert("L").point(lambda value: 255 if value >= 128 else 0)
                    save(folder / outline["file"], lambda partial: mask.resize(size, Image.Resampling.NEAREST).save(partial, "PNG"))


def fetch_boxes(folder):
    table = folder / "downloads" / Path(BOXES).name
    fetch(table, BOXES)
    files = {outline["name"]: outline["file"] for photo in records(PHOTOS) for outline in outlines(photo)}
    with table.open(newline="") as rows:
        boxes = {files[row["MaskPath"]]: [float(row[side]) for side in BOX_SIDES] for row in csv.DictReader(rows) if row["MaskPath"] in files}
    save(folder / PHOTOS / "boxes.json", lambda partial: partial.write_text(json.dumps(boxes)))


def fetch_cutouts(folder):
    packs = {}
    for name, url in PACKS.items():
        archive = folder / "downloads" / f"{name}.zip"
        fetch(archive, url)
        packs[name] = zipfile.ZipFile(archive)
        license = next(file for file in packs[name].namelist() if file.count("/") == 1 and Path(file).stem.startswith("LICENSE"))
        save(folder / name / "LICENSE", lambda partial: partial.write_bytes(packs[name].read(license)))
    roots = {name: pack.namelist()[0].split("/")[0] for name, pack in packs.items()}
    for record in records(CUTOUTS):
        pack = record["pack"]
        cutout = Image.open(io.BytesIO(packs[pack].read(f"{roots[pack]}/{record['path']}"))).convert("RGBA")
        save(folder / picture(CUTOUTS, record), lambda partial: cutout.save(partial, "PNG"))


def main():
    folder = Path(sys.argv[1])
    fetch_cutouts(folder)
    fetch_all(fetch_picture, PHOTOS, PHOTO, folder)
    fetch_all(fetch_picture, ARTWORKS, ARTWORK, folder)
    fetch_all(fetch_product, PRODUCTS, PRODUCT, folder)
    fetch_outlines(folder)
    fetch_boxes(folder)


if __name__ == "__main__":
    main()
