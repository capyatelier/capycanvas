import hashlib
from pathlib import Path

LISTS = Path(__file__).parent / "sources"
HELD_OUT_ONE_IN = 12
PHOTOS, ARTWORKS, CUTOUTS, PRODUCTS = "openimages", "pd12m", "cutouts", "products"
WORN = "Belt", "Boot", "Clothing", "Cowboy hat", "Diaper", "Dress", "Fedora", "Glove", "Hat", "High heels", "Jeans", "Miniskirt", "Scarf", "Seat belt", "Shirt", "Shorts", "Skirt", "Sock", "Sombrero", "Suit", "Sun hat", "Swim cap", "Swimwear", "Tie", "Trousers", "Watch"
PIECES = "Bicycle wheel", "Door handle", "Drinking straw", "Human ear", "Human mouth", "Vehicle registration plate", "Wheel"
IN_A_GLASS = "Beer", "Cocktail", "Coffee", "Drink", "Juice", "Milk", "Tea", "Wine"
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


def fractions(box):
    left, top, right, bottom, width, height = map(int, box.split(","))
    return [left / width, top / height, right / width, bottom / height]


def may_be_a_part(chosen, number):
    if chosen["kinds"]:
        return chosen["kinds"][number] in {*WORN, *PIECES, *IN_A_GLASS}
    return chosen["boxes"] is None


def training_pictures():
    earlier = {record["picture"]: record for record in records("subjects")}
    pictures = []
    for source in (PHOTOS, ARTWORKS):
        for record in records(source):
            file = picture(source, record)
            chosen = dict(file=file, id=record["id"], look="art" if record.get("use") == "art" else "photo", looks=1, boxes=None, outlines=[], kinds=[])
            if known := earlier.get(file):
                chosen |= dict(looks=int(known["looks"]), boxes=[fractions(box) for box in known["boxes"].split(";") if box])
            elif source == PHOTOS:
                chosen |= dict(outlines=[outline["file"] for outline in outlines(record)], kinds=[outline["kind"] for outline in outlines(record)])
            if record.get("use") != "background" and chosen["boxes"] != []:
                pictures.append(chosen)
    return pictures
