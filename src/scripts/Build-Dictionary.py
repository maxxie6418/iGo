#!/usr/bin/env python3
"""Build a local ISPDIC01 pack on macOS with Python 3's standard library."""
import csv
import gzip
import hashlib
from pathlib import Path
import re
import struct
from tempfile import TemporaryDirectory
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[2] / ".tmp" / "dictionary"
COMMIT = "39cfb9672c0906b63569e0453c2e6abfb9ab182a"
BASE = f"https://raw.githubusercontent.com/skywind3000/ECDICT/{COMMIT}"
CEDICT = "https://www.mdbg.net/chinese/export/cedict/cedict_1_0_ts_utf-8_mdbg.txt.gz"
ZH_HASH = "e42334e290d44f3c3909f4e40a3daacd0e372e8bcd42915ce629fb5d650be9e2"
EN_HASH = "d1ecbdf9ee2b920afb6f430ca6b6bb9f559588cf0dff86e04bd255f9390843cc"
LICENSE_HASH = "f8552dd246f61a4e064569eae6194a01c6b3d63b03bf27c6ca863593c549ed0f"


def source(name, url, digest):
    path = ROOT / "source" / name
    if path.exists():
        data = path.read_bytes()
    else:
        with urlopen(url, timeout=180) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"{name}: SHA-256 mismatch. Verify the snapshot and licence before updating.")
    if not path.exists():
        path.write_bytes(data)
    return path


def normalize(word):
    word = "".join(chr(ord(c) - 0xfee0) if "！" <= c <= "～" else c for c in word.strip())
    if not word:
        raise ValueError("Empty headword")
    return word.lower().replace("’", "'").replace("‘", "'")


def build(csv_path, archive, output):
    data = bytearray()
    keys = []

    def save(fields, names):
        if any(re.search(r"[\r\n\t\0]", field) for field in fields):
            raise ValueError("Invalid record separator")
        record = "\t".join(fields).encode()
        for name in names:
            keys.append((name.encode(), len(data), len(record)))
        data.extend(record)

    with csv_path.open(encoding="utf-8-sig", newline="") as stream:
        rows = csv.reader(stream, strict=True)
        if next(rows) != "word phonetic definition translation pos collins oxford tag bnc frq exchange detail audio".split():
            raise ValueError("Invalid ECDICT header")
        count = 0
        for row in rows:
            if len(row) != 13:
                raise ValueError("Invalid ECDICT row")
            if 0 < int(row[9]) <= 30000:
                names = {"e" + normalize(row[0])}
                for form in row[10].split("/"):
                    if len(form) > 2 and form[1] == ":" and form[0] in "spdirt3":
                        names.add("f" + normalize(form[2:]))
                save(row, names)
                count += 1
        if count != 26964:
            raise ValueError("Incomplete ECDICT snapshot")

    header = []
    count = 0
    with gzip.open(archive, "rt", encoding="utf-8") as stream:
        for line in stream:
            if line.startswith("#"):
                header.append(line.rstrip())
            elif line.strip():
                match = re.fullmatch(r"(\S+) (\S+) \[(.*?)\] /(.+)/", line.rstrip())
                if not match:
                    raise ValueError("Invalid CC-CEDICT row")
                save(match.groups(), {"c" + normalize(word) for word in match.groups()[:2]})
                count += 1
    if (not count or f"#! entries={count}" not in header or
            "#! license=https://creativecommons.org/licenses/by-sa/4.0/" not in header):
        raise ValueError("Invalid CC-CEDICT count or licence")

    with output.open("xb") as stream:
        index_size = sum(7 + len(key) for key, _, _ in keys)
        stream.write(struct.pack("<8sIII", b"ISPDIC01", len(keys), index_size, len(data)))
        for key, offset, length in sorted(keys):
            stream.write(struct.pack("<B", len(key)) + key + struct.pack("<IH", offset, length))
        stream.write(data)
    return "\n".join(header)


def main():
    (ROOT / "source").mkdir(parents=True, exist_ok=True)
    archive = source(f"cedict-{ZH_HASH}.gz", CEDICT, ZH_HASH)
    csv_path = source("ecdict.csv", BASE + "/ecdict.csv", EN_HASH)
    license_path = source("LICENSE", BASE + "/LICENSE", LICENSE_HASH)
    with TemporaryDirectory(dir=ROOT) as tmp:
        pack = Path(tmp) / "zh-en.isd"
        notice = Path(tmp) / "NOTICE.txt"
        header = build(csv_path, archive, pack)
        digest = hashlib.sha256(pack.read_bytes()).hexdigest()
        notice.write_text(f"""iGo local dictionary, format 1. For local development only.
zh-en.isd SHA-256 {digest}
https://github.com/skywind3000/ECDICT/tree/{COMMIT}
ecdict.csv SHA-256 {EN_HASH}
Selected records with 0 < frq <= 30000. Indexed headwords and inflections.
{license_path.read_text(encoding="utf-8")}

{CEDICT}
cedict_1_0_ts_utf-8_mdbg.txt.gz SHA-256 {ZH_HASH}
Reformatted and indexed traditional and simplified forms. No definitions added.
CC-CEDICT and its adaptations remain under CC BY-SA 4.0.
{header}
""", encoding="utf-8")
        pack.replace(ROOT / pack.name)
        notice.replace(ROOT / notice.name)
        print(f"zh-en.isd SHA-256 {digest}")


if __name__ == "__main__":
    main()
