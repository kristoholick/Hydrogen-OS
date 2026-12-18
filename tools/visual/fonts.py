"""Cache the exact Latin webfonts used in the three references and prepare local TTFs."""
from base64 import b64encode
from hashlib import sha256
from pathlib import Path
from urllib.request import urlopen

from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

OUT = Path(__file__).resolve().parents[2] / "build/visual/fonts"
# Original Google Fonts responses for design-lab/index.html, restricted to the
# families and subsets actually requested for the three default screens.
FACES = [
    ("Cinzel", "normal", [400, 600, 700],
     "cinzel/v26/8vIJ7ww63mVu7gt79mT7.woff2",
     "09941fb1c169c38fd414536b37690057fc01b3117a5c63dd6571186540c8f370"),
    ("EB Garamond", "normal", [400, 500],
     "ebgaramond/v33/SlGUmQSNjdsmc35JDF1K5GR1SDk.woff2",
     "88603384163d301aebd5bd769832a8bfe3c9004ec24178417b9817f0ad32c63b"),
    ("EB Garamond", "italic", [400],
     "ebgaramond/v33/SlGFmQSNjdsmc35JDF1K5GRwUjcdlttVFm-rI7e8QL99U6g.woff2",
     "fc5851c4466e73bec048bb62d65f8abadf70d602816687e6d364214e35fa8abb"),
    ("Inter", "normal", [300, 400, 500, 600],
     "inter/v21/UcC73FwrK3iLTeHuS_nVMrMxCp50SjIa1ZL7.woff2",
     "7607354f1c7c3affaa83d5efbc70b35528d5f4a9d2976f5537c21a5ffc9caa90"),
    ("JetBrains Mono", "normal", [400],
     "jetbrainsmono/v24/tDbY2o-flEEny0FZhsfKu5WU4zr3E_BX0PnT8RD8yKxTOlOV.woff2",
     "14425ba9c695763c1547f48a206b7aa60350a33ae23de09f0407877f3fcd89eb"),
]


def prepare():
    OUT.mkdir(parents=True, exist_ok=True)
    rules = []
    for family, style, weights, remote, digest in FACES:
        name = family.replace(" ", "") + "-" + style
        source = OUT / (name + ".woff2")
        if source.exists():
            data = source.read_bytes()
        else:
            with urlopen("https://fonts.gstatic.com/s/" + remote, timeout=30) as response:
                data = response.read()
        if sha256(data).hexdigest() != digest:
            raise ValueError(f"Unexpected font bytes for {source}")
        source.write_bytes(data)
        font = TTFont(source, recalcTimestamp=False)
        for weight in weights:
            rules.append(
                f"@font-face {{font-family:'{family}';font-style:{style};font-weight:{weight};"
                f"font-display:swap;src:url(data:font/woff2;base64,{b64encode(data).decode()}) format('woff2');}}"
            )
            static = instantiateVariableFont(font, {"wght": weight}) if "fvar" in font else font
            static.flavor = None
            path = OUT / f"{name}-{weight}.ttf"
            static.save(path)
            with TTFont(path) as check:
                if check["OS/2"].usWeightClass != weight or "fvar" in check:
                    raise ValueError(f"Failed to prepare {path}")
            print(path.name, font["name"].getDebugName(5))
    (OUT / "fonts.css").write_text("\n".join(rules), encoding="utf-8")


if __name__ == "__main__":
    prepare()
