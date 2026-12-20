#!/usr/bin/env python3
"""Pins the spell checking dictionaries the app offers for download.

Reads the latest https://github.com/wooorm/dictionaries releases from npm and writes their versions,
sizes and hashes to crates/app/assets/dictionaries.json. Run it to pick up new dictionary versions,
then check them with the ignored every_listed_dictionary_works test:

    .github/scripts/generate-dictionaries.py target/dictionaries
    PEEPOCHAT_DICTIONARY_DIR=$PWD/target/dictionaries cargo test -p peepochat \
        every_listed_dictionary_works -- --ignored

Left out because spellbook cannot load them: br, hy, ia, la, mn, ne, rw, tlh.
Left out because they reject correctly spelled words: de-CH, ko.
"""
import hashlib
import json
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

OUTPUT = Path(__file__).resolve().parents[2] / "crates/app/assets/dictionaries.json"
CDN = "https://cdn.jsdelivr.net/npm"
SPANISH = {
    "AR": ("Argentina", "Argentina"),
    "BO": ("Bolivia", "Bolivia"),
    "CL": ("Chile", "Chile"),
    "CO": ("Colombia", "Colombia"),
    "CR": ("Costa Rica", "Costa Rica"),
    "CU": ("Cuba", "Cuba"),
    "DO": ("Dominican Republic", "República Dominicana"),
    "EC": ("Ecuador", "Ecuador"),
    "SV": ("El Salvador", "El Salvador"),
    "GT": ("Guatemala", "Guatemala"),
    "HN": ("Honduras", "Honduras"),
    "MX": ("Mexico", "México"),
    "NI": ("Nicaragua", "Nicaragua"),
    "PA": ("Panama", "Panamá"),
    "PY": ("Paraguay", "Paraguay"),
    "PE": ("Peru", "Perú"),
    "PH": ("Philippines", "Filipinas"),
    "PR": ("Puerto Rico", "Puerto Rico"),
    "US": ("United States", "Estados Unidos"),
    "UY": ("Uruguay", "Uruguay"),
    "VE": ("Venezuela", "Venezuela"),
}
LANGUAGES = {
    "bg": ("Bulgarian", "Български"),
    "ca": ("Catalan", "Català"),
    "ca-valencia": ("Catalan (Valencia)", "Català (València)"),
    "cs": ("Czech", "Čeština"),
    "cy": ("Welsh", "Cymraeg"),
    "da": ("Danish", "Dansk"),
    "de": ("German", "Deutsch"),
    "de-AT": ("German (Austria)", "Deutsch (Österreich)"),
    "el": ("Greek", "Ελληνικά"),
    "el-polyton": ("Greek (Polytonic)", "Ελληνικά (Πολυτονικό)"),
    "en": ("English (United States)", "English"),
    "en-AU": ("English (Australia)", "English"),
    "en-CA": ("English (Canada)", "English"),
    "en-GB": ("English (United Kingdom)", "English"),
    "en-ZA": ("English (South Africa)", "English"),
    "eo": ("Esperanto", "Esperanto"),
    "es": ("Spanish", "Español"),
    **{f"es-{code}": (f"Spanish ({name})", f"Español ({native})") for code, (name, native) in SPANISH.items()},
    "et": ("Estonian", "Eesti"),
    "eu": ("Basque", "Euskara"),
    "fa": ("Persian", "فارسی"),
    "fo": ("Faroese", "Føroyskt"),
    "fr": ("French", "Français"),
    "fur": ("Friulian", "Furlan"),
    "fy": ("Western Frisian", "Frysk"),
    "ga": ("Irish", "Gaeilge"),
    "gd": ("Scottish Gaelic", "Gàidhlig"),
    "gl": ("Galician", "Galego"),
    "he": ("Hebrew", "עברית"),
    "hr": ("Croatian", "Hrvatski"),
    "hu": ("Hungarian", "Magyar"),
    "hyw": ("Western Armenian", "Արեւմտահայերէն"),
    "ie": ("Interlingue", "Interlingue"),
    "is": ("Icelandic", "Íslenska"),
    "it": ("Italian", "Italiano"),
    "ka": ("Georgian", "ქართული"),
    "lb": ("Luxembourgish", "Lëtzebuergesch"),
    "lt": ("Lithuanian", "Lietuvių"),
    "ltg": ("Latgalian", "Latgalīšu"),
    "lv": ("Latvian", "Latviešu"),
    "mk": ("Macedonian", "Македонски"),
    "nb": ("Norwegian Bokmål", "Norsk bokmål"),
    "nds": ("Low German", "Plattdüütsch"),
    "nl": ("Dutch", "Nederlands"),
    "nn": ("Norwegian Nynorsk", "Norsk nynorsk"),
    "oc": ("Occitan", "Occitan"),
    "pl": ("Polish", "Polski"),
    "pt": ("Portuguese (Brazil)", "Português (Brasil)"),
    "pt-PT": ("Portuguese (Portugal)", "Português (Portugal)"),
    "ro": ("Romanian", "Română"),
    "ru": ("Russian", "Русский"),
    "sk": ("Slovak", "Slovenčina"),
    "sl": ("Slovenian", "Slovenščina"),
    "sr": ("Serbian (Cyrillic)", "Српски"),
    "sr-Latn": ("Serbian (Latin)", "Srpski"),
    "sv": ("Swedish", "Svenska"),
    "sv-FI": ("Swedish (Finland)", "Svenska (Finland)"),
    "tk": ("Turkmen", "Türkmençe"),
    "tlh-Latn": ("Klingon", "tlhIngan Hol"),
    "tr": ("Turkish", "Türkçe"),
    "uk": ("Ukrainian", "Українська"),
    "vi": ("Vietnamese", "Tiếng Việt"),
}


def fetch(url):
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                return response.read()
        except OSError as error:
            if attempt == 3:
                sys.exit(f"Could not fetch {url}: {error}")


def pin(language, downloads):
    code, (name, native) = language
    package = f"dictionary-{code.lower()}"
    version = json.loads(fetch(f"{CDN}/{package}/package.json"))["version"]
    entry = {"code": code, "name": name, "native": native, "version": version}
    for extension in ("aff", "dic"):
        content = fetch(f"{CDN}/{package}@{version}/index.{extension}")
        content.decode("utf-8")
        entry[extension] = {
            "size": len(content),
            "digest": f"sha256:{hashlib.sha256(content).hexdigest()}",
        }
        if downloads:
            directory = downloads / code
            directory.mkdir(parents=True, exist_ok=True)
            (directory / f"index.{extension}").write_bytes(content)
    return entry


def main():
    downloads = Path(sys.argv[1]) if len(sys.argv) > 1 else None
    with ThreadPoolExecutor(8) as pool:
        entries = list(pool.map(lambda language: pin(language, downloads), LANGUAGES.items()))
    entries.sort(key=lambda entry: entry["name"])
    payload = "[\n" + ",\n".join(f" {json.dumps(entry, ensure_ascii=False)}" for entry in entries) + "\n]\n"
    OUTPUT.write_text(payload, encoding="utf-8", newline="\n")
    print(f"Wrote {len(entries)} dictionaries to {OUTPUT.name}")


if __name__ == "__main__":
    main()
