#!/usr/bin/env python3
"""src/locales/hu.json a macos/i18n/hu-src/*.tsv fájlokból (kulcs<TAB>szöveg), az en.json
kulcssorrendjében. Ugyanazt ellenőrzi, mint a .uiverify/i18n.test.mjs: minden kulcs megvan,
nincs fölösleges, nincs új {helyőrző}, és a <címkék> egyeznek."""
import json, pathlib, re, sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
en = json.loads((ROOT / "src/locales/en.json").read_text(encoding="utf-8"))
hu = {}
for f in sorted((ROOT / "macos/i18n/hu-src").glob("*.tsv")):
    for n, line in enumerate(f.read_text(encoding="utf-8").split("\n"), 1):
        if not line:
            continue
        key, _, text = line.partition("\t")
        if key in hu:
            sys.exit(f"{f.name}:{n}: kétszer: {key}")
        hu[key] = text

ph = lambda s: sorted(re.findall(r"\{(\w+)\}", s))
tags = lambda s: "".join(re.findall(r"</?\w+>", s))
errors, out = [], {}

def build(src, prefix, dst):
    for k, v in src.items():
        key = prefix + k
        if isinstance(v, dict):
            dst[k] = {}
            build(v, key + ".", dst[k])
        elif key not in hu:
            errors.append(f"hiányzik: {key}")
        else:
            t = hu.pop(key)
            if extra := [p for p in ph(t) if p not in ph(v)]:
                errors.append(f"{key}: új helyőrző {extra}")
            if tags(t) != tags(v):
                errors.append(f"{key}: címkék eltérnek")
            if not t.strip() and v.strip():
                errors.append(f"{key}: üres")
            dst[k] = t

build(en, "", out)
errors += [f"fölösleges: {k}" for k in hu]
if errors:
    sys.exit("\n".join(errors))
(ROOT / "src/locales/hu.json").write_text(json.dumps(out, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print("src/locales/hu.json kész")
