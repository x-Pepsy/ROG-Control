"""Ricava da InterVariable.ttf i tre pesi usati dall'interfaccia.

Il motore grafico non applica i pesi dei caratteri variabili. Le cifre diventano
tutte larghe uguali, così i valori non ballano quando cambiano.

    pip install fonttools
    python assets/make-fonts.py percorso/di/InterVariable.ttf
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

FAMILY = "Inter ROG"
WEIGHTS = {400: "Regular", 500: "Medium", 600: "SemiBold"}
# Latino, greco, cirillico, punteggiatura, simboli di valuta e tecnici, frecce.
RANGES = [(0x20, 0x52F), (0x1E00, 0x1EFF), (0x2000, 0x22FF)]

for weight, style in WEIGHTS.items():
    font = TTFont(sys.argv[1])
    font = instancer.instantiateVariableFont(font, {"wght": weight, "opsz": 14})

    options = subset.Options(layout_features=["kern", "mark", "mkmk", "ccmp", "tnum"])
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=[c for a, b in RANGES for c in range(a, b + 1)])
    subsetter.subset(font)

    gsub = font["GSUB"].table
    tabular = {}
    for record in gsub.FeatureList.FeatureRecord:
        if record.FeatureTag == "tnum":
            for index in record.Feature.LookupListIndex:
                for table in gsub.LookupList.Lookup[index].SubTable:
                    tabular |= getattr(getattr(table, "ExtSubTable", table), "mapping", {})
    for cmap in font["cmap"].tables:
        for digit in map(ord, "0123456789"):
            if digit in cmap.cmap:
                cmap.cmap[digit] = tabular[cmap.cmap[digit]]

    names = font["name"]
    for name_id in (16, 17, 21, 22, 25):
        names.removeNames(nameID=name_id)
    legacy = FAMILY if weight == 400 else f"{FAMILY} {style}"
    for name_id, text in {
        1: legacy,
        2: "Regular",
        3: f"{FAMILY} {style}",
        4: f"{FAMILY} {style}",
        6: f"InterROG-{style}",
        16: FAMILY,
        17: style,
    }.items():
        names.setName(text, name_id, 3, 1, 0x409)
    font["OS/2"].usWeightClass = weight
    font.save(Path(__file__).with_name(f"InterROG-{style}.ttf"))
