#!/usr/bin/env python3
"""A Mac-app String Catalog-ja (Localizable.xcstrings) a JSON-fordításokból.

Angol:  src/locales/en.json  +  macos/i18n/en-mac.json (csak a Mac-app saját kulcsai)
Magyar: src/locales/hu.json + macos/i18n/hu-mac.json (Mac-kulcsok)

Csak azok a kulcsok kerülnek a katalógusba, amelyeket a Swift-kód L("…")-lel használ.
A <strong>…</strong> jelölésből **…** (Markdown) lesz. Hiányzó fordításnál hibával kilép.

    python3 macos/scripts/make-strings.py
"""
import json
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
MAC = ROOT / "macos"


def flat(obj, prefix=""):
    out = {}
    for k, v in obj.items():
        key = f"{prefix}{k}"
        if isinstance(v, dict):
            out.update(flat(v, key + "."))
        else:
            out[key] = v
    return out


def load(*paths):
    merged = {}
    for p in paths:
        if p.exists():
            merged.update(flat(json.loads(p.read_text(encoding="utf-8"))))
    return merged


def md(text):
    return re.sub(r"</?strong>", "**", text)


en = load(ROOT / "src/locales/en.json", MAC / "i18n/en-mac.json")
hu_src = ROOT / "src/locales/hu.json"
hu = load(hu_src, MAC / "i18n/hu-mac.json")

used = set()
for f in (MAC / "Skykeep").rglob("*.swift"):
    used.update(re.findall(r'\bL\("([\w.]+)"', f.read_text(encoding="utf-8")))

# A Mac-app saját kulcsai mind bekerülnek: egy részüket nem L("…") literál, hanem táblázat
# használja (EngineMessages.swift).
used.update(k for k in en if k.startswith("mac."))

missing = [f"{lang}: {k}" for k in sorted(used) for lang, d in (("en", en), ("hu", hu)) if k not in d]
if missing:
    sys.exit("Hiányzó fordítás:\n  " + "\n  ".join(missing))

strings = {
    k: {
        "extractionState": "manual",
        "localizations": {
            lang: {"stringUnit": {"state": "translated", "value": md(d[k])}}
            for lang, d in (("en", en), ("hu", hu))
        },
    }
    for k in sorted(used)
}
catalog = {"sourceLanguage": "en", "strings": strings, "version": "1.0"}
out = MAC / "Skykeep/Resources/Localizable.xcstrings"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps(catalog, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(f"{len(strings)} kulcs → {out.relative_to(ROOT)}")
