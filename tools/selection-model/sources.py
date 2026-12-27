import hashlib
from pathlib import Path

LISTS = Path(__file__).parent / "sources"
HELD_OUT_ONE_IN = 12
PHOTOS, ARTWORKS, CUTOUTS = "openimages", "pd12m", "cutouts"
MAKERS = {
    PHOTOS: lambda record: record["author"],
    ARTWORKS: lambda record: record["id"],
    CUTOUTS: lambda record: record["path"].split("/")[1 if record["pack"] == "fluent" else 2],
}


def records(source):
    header, *rows = (LISTS / f"{source}.tsv").read_text().splitlines()
    names = header.split("\t")
    return [dict(zip(names, row.split("\t"))) for row in rows]


def picture(source, record):
    return f"{record['pack']}/{record['id']}.png" if source == CUTOUTS else f"{source}/{record['id']}.jpg"


def outlines(photo):
    pairs = [entry.split("=") for entry in photo["outlines"].split(";")]
    return [dict(file=f"{PHOTOS}/{photo['id']}.{number}.png", name=f"{photo['id']}_{name}.png", kind=kind) for number, (name, kind) in enumerate(pairs)]


def held_out(source, record):
    return int(hashlib.sha256(MAKERS[source](record).encode()).hexdigest(), 16) % HELD_OUT_ONE_IN == 0


def split(source, part):
    return [record for record in records(source) if held_out(source, record) == bool(part)]
