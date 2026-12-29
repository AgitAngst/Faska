"""Проверка версии и локальная упаковка Faska для Windows x64. Python 3.11+, без внешних пакетов."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[1]
HOST = "x86_64-pc-windows-msvc"


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, encoding="utf-8").strip()


def release_info(tag):
    package = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    version = package["version"]
    if package["name"] != "faska" or not re.fullmatch(r"\d+\.\d+\.\d+", version):
        raise SystemExit("Expected the faska package with version X.Y.Z")
    if package.get("license") != "MIT":
        raise SystemExit("Expected the MIT license in Cargo.toml")
    license_path = ROOT / "LICENSE"
    if not license_path.is_file():
        raise SystemExit("Missing Faska LICENSE")
    license_text = " ".join(license_path.read_text(encoding="utf-8").split())
    if not (
        license_text.startswith("MIT License Copyright (c) ")
        and "Permission is hereby granted, free of charge" in license_text
        and "copies or substantial portions of the Software." in license_text
        and license_text.endswith("OTHER DEALINGS IN THE SOFTWARE.")
    ):
        raise SystemExit("Expected the complete MIT notice in LICENSE")
    if tag is not None and tag != f"v{version}":
        raise SystemExit(f"Tag must be v{version}")
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    if [p["version"] for p in lock["package"] if p["name"] == "faska"] != [version]:
        raise SystemExit("Cargo.lock does not match the Faska version")
    guide = (ROOT / "docs/README.md").read_text(encoding="utf-8")
    if f"Версия программы: {version}" not in guide.splitlines():
        raise SystemExit("Update the version in docs/README.md")
    log = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    sections = re.split(r"^## (.+)$", log, flags=re.MULTILINE)
    if len(sections) < 3 or sections[1] != version or sections[1::2].count(version) != 1 or not sections[2].strip():
        raise SystemExit(f"Expected a single, non-empty top changelog entry for {version}")
    return version, sections[2].strip() + "\n"


def notices(metadata, rust_docs):
    # Группируем одинаковые тексты, сохраняя у каждого перечень пакетов и версий.
    groups = {}
    for package in metadata["packages"]:
        if package["id"] == metadata["resolve"]["root"]:
            continue
        name, version = package["name"], package["version"]
        folder = Path(package["manifest_path"]).parent
        if name == "anvil-gpui":
            folder = next(p for p in folder.parents if (p / ".git").exists())
        texts = [
            path.read_text(encoding="utf-8-sig").strip()
            for path in sorted(folder.iterdir())
            if path.is_file() and not path.is_symlink()
            and path.name.lower().startswith(("license", "licence", "notice", "copying", "copyright"))
        ]
        # В архиве crates.io нет файла LICENSE. Оба исходных проекта дают
        # одинаковый выбор лицензий, в поставку включаем вариант MIT.
        # https://github.com/ufbx/ufbx-rust/blob/acacf90d12837e64d8a5aee605d770a35ac9ed95/LICENSE
        # https://github.com/ufbx/ufbx/blob/v0.25.0/LICENSE
        if (name, version, package["license"]) == ("ufbx", "0.11.8", "MIT OR Unlicense"):
            template = (rust_docs / "licenses/MIT.txt").read_text(encoding="utf-8")
            texts = [template.replace("<year> <copyright holders>", "2020 Samuli Raivio").strip()]
            if "Copyright (c) 2020 Samuli Raivio" not in texts[0]:
                raise SystemExit("Check the ufbx copyright notice")
        # В этих архивах crates.io лицензия указана только в метаданных.
        if not texts and package["license"] in ("MIT OR Apache-2.0", "MIT/Apache-2.0"):
            texts = [(rust_docs / "licenses/Apache-2.0.txt").read_text(encoding="utf-8").strip()]
        if not texts and package["license"] == "MIT":
            copyright_notice = {
                # https://github.com/DioxusLabs/taffy/blob/d0ab9cf7344d702d2d24774d31e5237bde989c14/LICENSE
                ("taffy", "0.16.1"): "2018 Visly Inc.\nCopyright (c) 2026 Taffy Authors",
                ("seahash", "4.1.0"): "ticki, Tom Almeida and SeaHash contributors",
            }.get((name, version))
            if copyright_notice:
                template = (rust_docs / "licenses/MIT.txt").read_text(encoding="utf-8")
                texts = [template.replace("<year> <copyright holders>", copyright_notice).strip()]
        if not texts or not all(texts):
            raise SystemExit(f"Review missing license text for {name} {version}")
        for text in texts:
            groups.setdefault(text, []).append(f"{name} {version} ({package['license']})")
    header = "Faska — third-party notices for Windows dependencies, including build tools"
    return "\n\n".join([header] + ["\n".join(names) + "\n\n" + text for text, names in groups.items()]) + "\n"


def package_windows(version, notes, preview):
    if f"host: {HOST}" not in output("rustc", "-vV").splitlines():
        raise SystemExit(f"Build the release on {HOST}")
    if output("git", "rev-parse", "--is-shallow-repository") != "false":
        raise SystemExit("Full Git history is required for the build number")
    if not preview and output("git", "status", "--porcelain"):
        raise SystemExit("Commit the release first or use --preview to test the package")
    head = output("git", "rev-parse", "HEAD")
    build = output("git", "rev-list", "--count", "HEAD")
    home = Path.home()
    cargo = Path(os.environ.get("CARGO_HOME", home / ".cargo"))
    # Пути к исходникам попадают в сообщения об ошибках даже в оптимизированном exe.
    paths = [(home, "/user"), (cargo, "/cargo"), (ROOT, "/faska")]
    flags = "\x1f".join(f"--remap-path-prefix={path}={alias}" for path, alias in paths)
    # В assert из заголовков C (включая ufbx.h) MSVC подставляет __FILE__
    # в UTF-16. Rust-флаги туда не попадают. MSVC берёт первое совпадение.
    mappings = [f"/pathmap:{path}={alias}" for path, alias in sorted(paths, key=lambda p: -len(p[0].parts))]
    cl = subprocess.list2cmdline(["/experimental:deterministic", *mappings])
    build_env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": flags, "CL": f"{cl} {os.environ.get('CL', '')}".rstrip()}
    subprocess.run(
        ["cargo", "build", "--locked", "--release", "--bin", "faska", "-j", "4"],
        cwd=ROOT, env=build_env, check=True,
    )
    metadata = json.loads(output("cargo", "metadata", "--locked", "--offline", "--format-version", "1",
                                 "--filter-platform", HOST))
    target = Path(metadata["target_directory"])
    binary = (target / "release/faska.exe").read_bytes()
    stamp = re.escape(f"{version}.{build}".encode())
    if not re.search(rb"(?<![\d.])" + stamp + rb"(?!\d)", binary):
        raise SystemExit("Executable build number does not match HEAD")
    rust_docs = Path(output("rustc", "--print", "sysroot")) / "share/doc/rust"
    files = {
        "faska.exe": binary,
        "README.md": (ROOT / "README.md").read_bytes(),
        "LICENSE": (ROOT / "LICENSE").read_bytes(),
        "THIRD-PARTY-NOTICES.txt": notices(metadata, rust_docs).encode(),
        "Rust-COPYRIGHT-library.html": (rust_docs / "COPYRIGHT-library.html").read_bytes(),
    }
    for name, data in files.items():
        lower = data.lower()
        for path, _ in paths:
            for prefix in (str(path), path.as_posix()):
                if any(prefix.lower().encode(enc) in lower for enc in ("utf-8", "utf-16le")):
                    raise SystemExit(f"Local build path found in {name}")
    if not preview and (output("git", "rev-parse", "HEAD") != head or output("git", "status", "--porcelain")):
        raise SystemExit("The release checkout changed during the build")
    dist = target / ("dist-preview" if preview else "dist")
    dist.mkdir(exist_ok=True)
    archive = dist / f"faska-{version}-windows-x64.zip"
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
        for name, data in files.items():
            bundle.writestr(name, data)
    with zipfile.ZipFile(archive) as bundle:
        if bundle.namelist() != list(files) or bundle.testzip() is not None:
            raise SystemExit("Archive verification failed")
    checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
    (dist / "SHA256SUMS").write_text(f"{checksum}  {archive.name}\n", encoding="ascii", newline="\n")
    (dist / "notes.md").write_text(notes, encoding="utf-8", newline="\n")
    print(f"Faska {version}.{build}: {archive.name}  SHA-256 {checksum}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="Validate the release metadata without building")
    mode.add_argument("--preview", action="store_true", help="Build a test archive from the working tree")
    parser.add_argument("--tag", help="Expected tag, e.g. v0.3.1")
    args = parser.parse_args()
    version, notes = release_info(args.tag)
    print(f"MIT license and changelog verified for Faska v{version}")
    if not args.check:
        package_windows(version, notes, args.preview)
