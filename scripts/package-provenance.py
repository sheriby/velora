"""生成包内构建输入与依赖归属文件，并将它们随 Windows 免安装版分发。"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile


ROOT = Path(__file__).resolve().parent.parent


def run(*arguments):
    return subprocess.check_output(arguments, cwd=ROOT, text=True, encoding="utf-8").strip()


def digest(path):
    with path.open("rb") as source:
        checksum = hashlib.sha256()
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            checksum.update(chunk)
        return checksum.hexdigest()


def write_json(path, value):
    with path.open("w", encoding="utf-8", newline="\n") as output:
        json.dump(value, output, ensure_ascii=False, sort_keys=True, indent=2)
        output.write("\n")


def dependencies(target):
    metadata = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1",
                              "--filter-platform", target))
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    packages = {package["id"]: package for package in metadata["packages"]}
    visited = set()
    pending = [metadata["resolve"]["root"]]
    while pending:
        item = pending.pop()
        if item in visited:
            continue
        visited.add(item)
        pending.extend(dep["pkg"] for dep in nodes[item]["deps"]
                       if any(kind["kind"] != "dev" for kind in dep["dep_kinds"]))
    return sorted((packages[key] for key in visited), key=lambda p: (p["name"], p["version"]))


def attribution(packages, output):
    entries = []
    texts = {}
    names = ("license", "licence", "copying", "notice", "copyright", "ofl")
    for package in packages:
        directory = Path(package["manifest_path"]).parent
        files = {path for path in directory.iterdir()
                 if path.is_file() and path.name.lower().startswith(names)}
        if package["license_file"]:
            files.add(directory / package["license_file"])
        for subdir in ["licenses", "LICENSES", "fonts"]:
            location = directory / subdir
            if location.is_dir():
                files.update(path for path in location.rglob("*") if path.is_file()
                             and (subdir != "fonts" or path.name.lower().startswith(names) or "notice" in path.stem.lower()))
        notices = []
        for path in sorted(files):
            if path.suffix.lower() in {".rs", ".png", ".pdf", ".ttf", ".otf"}:
                continue
            key = digest(path)
            texts.setdefault(key, path.read_text(encoding="utf-8", errors="replace").strip())
            notices.append({"文件": os.path.relpath(path, directory).replace(os.sep, "/"), "sha256": key})
        entries.append({"依赖": package["name"], "版本": package["version"],
                        "上游": package["repository"], "声明": package["license"],
                        "来源": package["source"] or str(directory.relative_to(ROOT)).replace(os.sep, "/"),
                        "字体文件": {path.relative_to(directory).as_posix(): digest(path)
                                 for path in sorted((directory / "fonts").rglob("*"))
                                 if path.suffix.lower() in {".otf", ".ttf", ".woff", ".woff2"}},
                        "归属文件": notices})
    with output.open("w", encoding="utf-8", newline="\n") as report:
        report.write("Velora 构建依赖与归属\n\n")
        for entry in entries:
            references = ", ".join(item["sha256"] for item in entry["归属文件"])
            report.write(f'{entry["依赖"]} {entry["版本"]}  {entry["声明"] or ""}  {entry["上游"] or ""}\n')
            if references:
                report.write(references + "\n")
        for key, text in sorted(texts.items()):
            report.write(f"\n===== {key} =====\n{text}\n")
    return entries


def prepare(output, binary):
    output.mkdir(parents=True, exist_ok=True)
    compiler = run("rustc", "-vV")
    target = re.search(r"^host: (.+)$", compiler, re.M).group(1)
    notices = output / "THIRD-PARTY.txt"
    entries = attribution(dependencies(target), notices)
    tools = {"rustc": compiler, "cargo": run("cargo", "-V"), "系统": platform.platform()}
    if platform.system() == "Darwin":
        tools.update(SDK=run("xcrun", "--show-sdk-version"), Clang=run("xcrun", "clang", "--version"),
                     链接器=run("xcrun", "ld", "-version_details"),
                     pkgbuild=digest(Path("/usr/bin/pkgbuild")), productbuild=digest(Path("/usr/bin/productbuild")),
                     hdiutil=digest(Path("/usr/bin/hdiutil")))
    elif platform.system() == "Windows":
        for name, variable in [("fxc", "GPUI_FXC_PATH"), ("makensis", "VELORA_NSIS_COMPILER")]:
            tools[name] = digest(Path(os.environ[variable]))
        tools["Windows SDK"] = os.environ.get("WindowsSDKVersion") or Path(os.environ["GPUI_FXC_PATH"]).parent.parent.name
        tools["MSVC"] = os.environ.get("VCToolsVersion")
        tools["Windows Rust 编译选项"] = os.environ.get("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS")
    elif platform.system() == "Linux":
        tools["C 编译器"] = run("cc", "--version")
        tools["tar"] = run("tar", "--version").splitlines()[0]
    else:
        raise SystemExit(f"不支持打包的系统：{platform.system()}")
    paths = run("git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--",
                "Cargo.toml", "Cargo.lock", "build.rs", ".cargo", "src", "assets", "resources",
                "scripts/package*", "scripts/install-linux-build-deps.sh", "vendor", ".github/workflows/release.yml").split("\0")
    inputs = {name: digest(ROOT / name) for name in paths if (ROOT / name).is_file()}
    ci = {key: os.environ[key] for key in ["GITHUB_SHA", "ImageOS", "ImageVersion", "RUNNER_ARCH"]
          if key in os.environ}
    write_json(output / "BUILD-INPUTS.json",
               {"提交": run("git", "rev-parse", "HEAD"), "目标": target, "配置": "release --locked",
                "子模块": run("git", "submodule", "status", "--recursive").splitlines(),
                "工具": tools, "流水线": ci,
                "流水线操作": sorted(set(re.findall(r"uses:\s*([^\s#]+)", (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")))),
                "输入文件": inputs, "依赖": entries,
                "可执行文件SHA256": digest(binary), "归属清单SHA256": digest(notices)})


def windows_zip(output, binary, notices):
    files = (binary, ROOT / "LICENSE-APACHE", notices / "BUILD-INPUTS.json", notices / "THIRD-PARTY.txt")
    with tempfile.TemporaryDirectory(dir=output.parent) as directory:
        staged = Path(directory) / output.name
        with ZipFile(staged, "w", compression=ZIP_DEFLATED) as archive:
            for path in files:
                archive.write(path, path.name)
        staged.replace(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    first = sub.add_parser("prepare")
    first.add_argument("directory", type=Path)
    first.add_argument("binary", type=Path)
    second = sub.add_parser("windows-zip")
    second.add_argument("output", type=Path)
    second.add_argument("binary", type=Path)
    second.add_argument("notices", type=Path)
    args = parser.parse_args()
    if args.command == "prepare":
        prepare(args.directory, args.binary)
    else:
        windows_zip(args.output, args.binary, args.notices)
