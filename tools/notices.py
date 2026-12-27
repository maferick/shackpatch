"""Makes THIRD-PARTY-NOTICES.md: whose work is in the program, and under which licence.

    python tools/notices.py           write the file
    python tools/notices.py --check   fail if the file is not up to date

Both fail if any crate in Cargo.lock, also for another system or only for building, has a licence
that is not in ALLOWED. Look at the licence before you add it there.
"""

import hashlib
import json
import re
import subprocess
import sys
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-NOTICES.md"
TARGET = "x86_64-pc-windows-msvc"
WIDTH = 100

# In order of preference, for crates that offer a choice. Each asks no more than to be named, and
# its text to be passed on.
ALLOWED = [
    "MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-3-Clause", "BSD-2-Clause", "BSD-1-Clause", "ISC",
    "Zlib", "Unicode-3.0", "MIT-0", "0BSD", "CC0-1.0", "Unlicense", "OFL-1.1", "Ubuntu-font-1.0",
]
# Licences that are only fine for these crates.
ONLY_FOR = {"MPL-2.0": ["audio_thread_priority"]}

# Words that tell which licence a text is.
MARKS = {
    "MIT": "permission is hereby granted, free of charge",
    "Apache-2.0": "apache license",
    "BSD-3-Clause": "redistribution and use in source and binary forms",
    "BSD-2-Clause": "redistribution and use in source and binary forms",
    "ISC": "permission to use, copy, modify, and",
    "Zlib": "this software is provided 'as-is'",
    "Unicode-3.0": "unicode license v3",
    "MPL-2.0": "mozilla public license",
    "OFL-1.1": "sil open font license",
    "Ubuntu-font-1.0": "ubuntu font licence",
}


def metadata(*more):
    command = ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", str(ROOT / "Cargo.toml"), *more]
    return json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout.decode("utf-8"))


def choose(expression, crate):
    """The licences that apply, taking the most permissive of each choice. None if none is allowed."""
    words = re.findall(r"\(|\)|[^\s()/]+|/", expression)
    words = ["OR" if w == "/" else w for w in words]

    def rank(option):
        return (len(option), max((ALLOWED + list(ONLY_FOR)).index(x) for x in option))

    def any_of(i):
        options, i = [], i
        while True:
            option, i = all_of(i)
            options.append(option)
            if i >= len(words) or words[i] != "OR":
                fine = [o for o in options if o is not None]
                return (min(fine, key=rank) if fine else None), i
            i += 1

    def all_of(i):
        out = []
        while True:
            one, i = single(i)
            out = None if out is None or one is None else out + one
            if i >= len(words) or words[i] != "AND":
                return out, i
            i += 1

    def single(i):
        if words[i] == "(":
            inner, i = any_of(i + 1)
            assert words[i] == ")", expression
            return inner, i + 1
        name, i = words[i], i + 1
        if i < len(words) and words[i] == "WITH":
            name, i = f"{name} WITH {words[i + 1]}", i + 2
        fine = name in ALLOWED or crate in ONLY_FOR.get(name, [])
        return ([name] if fine else None), i

    chosen, end = any_of(0)
    assert end == len(words), expression
    return chosen


def in_the_program(meta):
    """Every crate whose code ends up in the program: no build scripts, and nothing that only the
    compiler runs."""
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]
    seen, todo = set(), [root]
    while todo:
        i = todo.pop()
        if i in seen or any("proc-macro" in t["kind"] for t in packages[i]["targets"]):
            continue
        seen.add(i)
        todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    seen.remove(root)
    return sorted((packages[i] for i in seen), key=lambda p: (p["name"].lower(), p["version"]))


def texts(package):
    """The licence files of a crate, as (path, text)."""
    folder = Path(package["manifest_path"]).parent
    names = re.compile(r"(licen[cs]e|copying|notice|copyright|unlicense|ofl|ufl)", re.I)
    found = []
    for f in sorted(folder.rglob("*")):
        inside = f.relative_to(folder)
        fine = len(inside.parts) <= 2 and (names.search(inside.name) or names.fullmatch(inside.parts[0]))
        if f.is_file() and fine and f.suffix.lower() in ("", ".md", ".txt", ".mit", ".apache", ".rst"):
            found.append((inside.as_posix(), f.read_text("utf-8", "replace").replace("\r\n", "\n").lstrip("\ufeff")))
    return found


def is_copyright(line):
    return re.match(r"^[\s#*/>-]*(portions )?(copyright\s*(\(c\)|©|\d|[A-Z])|(\(c\)|©)\s*\d)", line, re.I) and not re.search(
        r"copyright (notice|owner|holder|licen|and|statement|\[|interest)|\[yyyy\]|\{yyyy\}", line, re.I)


def split(text):
    """The copyright lines, and the rest."""
    lines = text.split("\n")
    return [re.sub(r"\s+", " ", l).lstrip(" #*/>").rstrip(" #*/") for l in lines if is_copyright(l)], "\n".join(l for l in lines if not is_copyright(l))


def essence(licence, text):
    """What has to be equal for two texts to be the same licence."""
    t = re.sub(r"[^a-z0-9]+", " ", text.lower()).strip()
    if licence == "Apache-2.0":
        others = any(re.sub(r"[^a-z0-9]+", " ", MARKS[m]).strip() in t for m in ("MIT", "BSD-3-Clause", "ISC", "OFL-1.1"))
        return "apache" if "9 accepting warranty or additional liability" in t and not others else t
    start = re.sub(r"[^a-z0-9]+", " ", MARKS.get(licence, "")).strip()
    # A title and "All rights reserved" above the text make no difference.
    return t[t.find(start):] if start and start in t else t


def wrap(text):
    out = []
    for line in text.strip("\n").split("\n"):
        line = line.rstrip().replace("\t", "    ")
        indent = re.match(r"\s*", line).group()
        out += textwrap.wrap(line, WIDTH, subsequent_indent=indent, break_long_words=True, break_on_hyphens=False) or [""]
    return "\n".join(out)


def without_mail(author):
    return re.sub(r"\s*<[^>]*>", "", author).strip()


def crates_sum(everything):
    names = sorted(f"{p['name']} {p['version']}\n" for p in everything if p["name"] != "shackpatch")
    return hashlib.sha256("".join(names).encode()).hexdigest()


def main():
    everything = metadata()["packages"]
    bad = [f"  {p['name']} {p['version']}: {p['license'] or 'no licence given'}"
           for p in everything if not p["license"] or choose(p["license"], p["name"]) is None]
    if bad:
        sys.exit("These licences are not on the list in tools/notices.py:\n" + "\n".join(bad))

    used = in_the_program(metadata("--filter-platform", TARGET))
    rows, groups, notices, missing = [], {}, [], []
    for p in used:
        name = f"{p['name']} {p['version']}"
        chosen = choose(p["license"], p["name"])
        offered = re.sub(r"\s*/\s*", " OR ", p["license"])
        choice = f" (chosen from: {offered})" if " OR " in offered else ""
        rows.append(f"- **{name}**: {' and '.join(chosen)}{choice}")
        files = texts(p)
        for licence in chosen:
            fitting = [(f, t) for f, t in files if MARKS.get(licence, licence.lower()) in re.sub(r"\s+", " ", t.lower())]
            # A file for this licence goes before one that happens to mention it.
            word = licence.split("-")[0].lower()
            fitting.sort(key=lambda x: (word not in x[0].lower(), x[0]))
            if not fitting:
                missing.append(name)
                who = ", ".join(filter(None, map(without_mail, p["authors"])))
                groups.setdefault(licence, {}).setdefault(None, []).append((name, [f"by {who}"] if who else [], None, None))
                continue
            # Most crates have one text. The fonts have one for each.
            for _, text in fitting if licence in ("OFL-1.1", "Ubuntu-font-1.0") else fitting[:1]:
                who, rest = split(text)
                key = essence(licence, rest)
                if key == "apache":
                    rest = rest.split("END OF TERMS AND CONDITIONS")[0]
                groups.setdefault(licence, {}).setdefault(key, []).append((name, who, rest, text))
        if "Apache-2.0" in chosen:
            notices += [(name, t) for f, t in files if Path(f).name.lower().startswith("notice")]
        if p["name"] == "epaint_default_fonts":
            for f in sorted((Path(p["manifest_path"]).parent / "fonts").glob("*.txt")):
                text = f.read_text("utf-8", "replace").replace("\r\n", "\n")
                if "OFL" not in f.name and "UFL" not in f.name:
                    notices.append((f"{name}, {f.name}", text))

    font = (ROOT / "assets/fonts/OFL.txt").read_text("utf-8").replace("\r\n", "\n")
    who, rest = split(font)
    groups.setdefault("OFL-1.1", {}).setdefault(essence("OFL-1.1", rest), []).insert(0, ("Barlow Semi Condensed", who, rest, font))
    groups["MIT"].setdefault(None, []).append(("Rust standard library", ["by The Rust Project Developers"], None, None))
    phosphor = "Phosphor icons"
    groups["MIT"].setdefault(None, []).append((phosphor, ["Copyright (c) 2020 Phosphor Icons"], None, None))

    mpl = next(p for p in used if p["name"] == "audio_thread_priority")
    out = f"""<!-- Made by tools/notices.py. Do not edit. -->
<!-- crates: {crates_sum(everything)} -->

# Other people's work in ShackPatch

ShackPatch itself is under the MIT licence, see LICENSE. It is built with the work below, by many
people. Thank you.

Where a crate offers a choice of licences, the most permissive one was taken. The line says so.

## Fonts and icons

- **Barlow Semi Condensed**: OFL-1.1, https://github.com/jpt/barlow
- **{phosphor}**: MIT, https://phosphoricons.com, by way of the crate egui-phosphor
- **Hack, Ubuntu Light, Noto Emoji and emoji-icon-font**: for characters that Barlow does not have,
  by way of the crate epaint_default_fonts

## A crate with a condition of its own

**{mpl['name']} {mpl['version']}** is under the Mozilla Public License 2.0. It is used
unmodified. Its source code is at
https://crates.io/crates/{mpl['name']}/{mpl['version']} and
{mpl['repository']}

## Crates

These are the parts written in Rust that end up in the Windows program. Each can be found at
https://crates.io under its name.

- **Rust standard library**: MIT (chosen from: MIT OR Apache-2.0)
""" + "\n".join(rows) + "\n\n## Licence texts\n"

    order = {l: i for i, l in enumerate(ALLOWED + list(ONLY_FOR))}
    for licence in sorted(groups, key=order.get):
        variants = groups[licence]
        # Crates without a text of their own go with the most common one.
        most = max((k for k in variants if k is not None), key=lambda k: len(variants[k]))
        variants[most] += variants.pop(None, [])
        for n, key in enumerate(sorted(variants, key=lambda k: -len(variants[k]))):
            members = variants[key]
            out += f"\n### {licence}{'' if n == 0 else ', other wording'}\n\n"
            # A text that only one has is given as it is. The others are the same but for the names.
            alone = len(members) == 1
            for name in dict.fromkeys(m[0] for m in members):
                lines = list(dict.fromkeys(l for m in members if m[0] == name for l in m[1]))
                out += "\n".join(textwrap.wrap(f"- {name}" + (": " + "; ".join(lines) if lines and not alone else ""), WIDTH, subsequent_indent="  ")) + "\n"
            text = members[0][3] if alone else max((m[2] for m in members if m[2]), key=lambda t: max(map(len, t.split("\n"))) <= WIDTH and len(t) / t.count("\n"))
            out += f"\n```\n{wrap(text)}\n```\n"
    if notices:
        out += "\n## Notices that come with some of them\n"
        done = {}
        for name, text in notices:
            done.setdefault(text.strip(), []).append(name)
        for text, names in done.items():
            out += f"\n### {', '.join(names)}\n\n```\n{wrap(text)}\n```\n"

    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text("utf-8").replace("\r\n", "\n") != out:
            sys.exit("THIRD-PARTY-NOTICES.md is not up to date. Run: python tools/notices.py")
        print("THIRD-PARTY-NOTICES.md is up to date.")
        return
    OUT.write_bytes(out.encode("utf-8"))
    print(f"{len(used)} crates in the program, {len(everything)} in Cargo.lock, {len(out) // 1024} kB.")
    print(f"Without a licence text of their own: {', '.join(missing) or 'none'}")


if __name__ == "__main__":
    main()
