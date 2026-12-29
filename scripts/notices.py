"""Writes THIRD_PARTY_NOTICES.md: hand-written part for the native code, then every Rust crate that ends up
in the program with its license text. Run after changing dependencies: python scripts/notices.py"""
import json, pathlib, re, subprocess

root = pathlib.Path(__file__).resolve().parent.parent
read = lambda p: p.read_text(encoding="utf-8", errors="replace").strip()
run = lambda *a: subprocess.run(["cargo", *a], cwd=root, capture_output=True, text=True, encoding="utf-8", check=True).stdout
target = "x86_64-pc-windows-msvc"

used = set(re.findall(r"^(\S+) v(\S+)", run("tree", "-p", "pocketcam-bridge", "-e", "normal", "--target", target, "--prefix", "none", "--no-dedupe"), re.M))
packages = [p for p in json.loads(run("metadata", "--format-version", "1", "--filter-platform", target))["packages"] if (p["name"], p["version"]) in used and p["source"]]

out = ["# Third-party notices", "", "PocketCam Bridge contains code from the projects below. Their notices are kept as their licenses ask.", ""]


def add(title, note, *files):
    out.extend([f"## {title}", "", note, ""])
    for f in files:
        out.extend(["```text", read(f), "```", ""])


refs, native = root / "references", root / "native/third_party"
add("OmniCam", "https://github.com/Orest-Z/OmniCam, MIT. The native camera pipeline (`native/src`), parts of the phone page and the design of the TLS media path are adapted from it.", root / "licenses/OmniCam.txt")
add("RustyRelay", "https://github.com/Sujalx77/RustyRelay, MIT. The approach to capturing PC audio and playing it in a browser follows it.", root / "licenses/RustyRelay.txt")
add("softcam", "https://github.com/tshino/softcam, MIT. The DirectShow camera. It includes the DirectShow base classes from Microsoft's Windows classic samples, MIT, copyright (c) Microsoft Corporation.", native / "softcam/LICENSE")
add("libyuv", "https://chromium.googlesource.com/libyuv/libyuv, BSD 3-clause. Picture scaling and conversion.", native / "libyuv/LICENSE", native / "libyuv/PATENTS")

out.extend(["## Rust crates", ""])
texts, missing = {}, []
for p in sorted(packages, key=lambda p: p["name"]):
    folder = pathlib.Path(p["manifest_path"]).parent
    label = f"{p['name']} {p['version']} ({p['license'] or 'see text'})"
    files = [f for f in folder.rglob("*") if f.is_file() and re.match(r"(licen[sc]e|copying|copyright|notice|unlicense)", f.name, re.I) and f.suffix.lower() not in (".rs", ".html", ".py") and len(f.relative_to(folder).parts) <= 3]
    if not files:
        missing.append((label, p.get("repository") or "", p.get("authors") or []))
    for f in files:
        texts.setdefault(re.sub(r"\s+", " ", read(f)), (read(f), []))[1].append(label)
out.extend(["These crates ship no license file of their own; their metadata names the license:", ""])
out.extend(f"- {l}, {r} {', '.join(re.sub(r' *<.*?>', '', a) for a in au)}" for l, r, au in missing)
out.append("")
for text, names in sorted(texts.values(), key=lambda t: t[1][0]):
    out.extend(["### " + ", ".join(sorted(set(names))), "", "```text", text, "```", ""])
(root / "THIRD_PARTY_NOTICES.md").write_text("\n".join(out), encoding="utf-8", newline="\n")
licenses = sorted({p["license"] or "?" for p in packages})
print(len(packages), "crates,", len(texts), "texts,", len(missing), "without a file\n", "\n ".join(licenses))
