#!/usr/bin/env python3
"""Find the tools Kyber needs, and install the ones that don't take root. Stdlib only.

  kyber_deps.py ensure NAME...    node, pi, cargo, hf, tomli, llama-server

Prints `export` lines for the shell to eval; what it does is reported on stderr.

Installs go under ~/.local/state/kyber/tools (download caches under ~/.cache/kyber), are reused
on the next run, and are pinned below. Nothing here runs sudo, changes a system package or edits
a shell profile. What needs root is printed as one command for you to run.
"""
from __future__ import annotations

import hashlib
import io
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path

PYPI = "https://files.pythonhosted.org/packages/"
RUSTUP = "https://static.rust-lang.org/rustup/archive/1.29.4/{}-unknown-linux-gnu/rustup-init"
NODE = "https://nodejs.org/dist/v24.24.0/node-v24.24.0-linux-{}.tar.xz"
PINS = {
    "arch": platform.machine(),
    "node": {
        "version": "24.24.0",
        "x86_64": {"url": NODE.format("x64"),
                   "sha256": "e18f625c59096773a08eabc889e41a9b44a265478ca3ad36441b66f8216dde17"},
        "aarch64": {"url": NODE.format("arm64"),
                    "sha256": "1d72b6c0f94bed300f455af7a57c373b1b899cf6768c51176b336a200db5de31"},
    },
    "rust": {
        "version": "1.29.4", "toolchain": "1.101.0",
        "x86_64": {"url": RUSTUP.format("x86_64"),
                   "sha256": "dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13"},
        "aarch64": {"url": RUSTUP.format("aarch64"),
                    "sha256": "62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125"},
    },
    "uv": {
        "version": "0.14.0",
        "x86_64": {"url": PYPI + "82/2e/71128f4d8235d7d82560f0c9ab305f26880a2122e4402f464dff7aae14f1/"
                   "uv-0.14.0-py3-none-manylinux2014_x86_64.manylinux_2_17_x86_64.whl",
                   "sha256": "db600d1278ae358b79cad74f956e1e147a9d234303dbf67c2749bb9f0446bb66"},
        "aarch64": {"url": PYPI + "c3/9c/539451da25a0501c0512317f41678d73a97601e29693ea0737a4b3967c24/"
                    "uv-0.14.0-py3-none-manylinux2014_aarch64.manylinux_2_17_aarch64.musllinux_1_1_aarch64.whl",
                    "sha256": "8e0f49f43a6b8dffa1101e53543e751f8ef2b89e2554b820dfd556bc4a4ae3c3"},
    },
    "tomli": {
        "version": "2.5.0",
        "any": {"url": PYPI + "60/3f/3e3f8fd0919249b0200c80fbc4f9a1e70be19f9883da71dfb7f8b9ab8aca/"
                "tomli-2.5.0-py3-none-any.whl",
                "sha256": "32a7b79ac57a2e83670ce329ccf675798bc5a2094783a63676866b70503f2e2b"},
    },
    "hf": {"version": "2.9.0"},
    "pi": {"version": "1.12.0"},
}
# Tests point this at fake downloads.
if os.environ.get("KYBER_DEPS_PINS"):
    PINS.update(json.loads(Path(os.environ["KYBER_DEPS_PINS"]).read_text()))
NODE_MIN = (22, 19, 0)     # what Pi asks for
CARGO_MIN = (1, 88, 0)     # mcp/Cargo.toml's rust-version
BUILD_ESSENTIAL = "sudo apt-get install -y build-essential"


class DepError(Exception):
    """Something Kyber can't install by itself; the message says what to run."""


def version(text: str) -> tuple[int, ...] | None:
    found = re.search(r"(\d+)\.(\d+)\.(\d+)", text)
    return tuple(map(int, found.groups())) if found else None


class Deps:
    def __init__(self, env=None, pins=PINS, log=None):
        self.env = dict(os.environ if env is None else env)
        self.pins = pins
        self.log = log or sys.stderr
        self.installed: list[str] = []
        home = Path(self.env.get("HOME") or Path.home())
        self.home = home
        self.tools = Path(self.env.get("XDG_STATE_HOME") or home / ".local/state") / "kyber" / "tools"
        self.cache = Path(self.env.get("XDG_CACHE_HOME") or home / ".cache") / "kyber"

    # ------------------------------------------------------------------- helpers

    def say(self, text):
        print(f"   {text}", file=self.log, flush=True)

    def done(self, what, where):
        line = f"{what} -> {where}"
        self.installed.append(line)
        self.say(f"installed {line}")
        report = self.env.get("KYBER_DEPS_REPORT")
        if report:
            with open(report, "a", encoding="utf-8") as f:
                f.write(line + "\n")

    def which(self, name):
        return shutil.which(name, path=self.env.get("PATH", ""))

    def prepend(self, folder):
        parts = [p for p in self.env.get("PATH", "").split(os.pathsep) if p and p != str(folder)]
        self.env["PATH"] = os.pathsep.join([str(folder), *parts])

    def output(self, *argv):
        try:
            done = subprocess.run(argv, env=self.env, capture_output=True, text=True, timeout=600)
        except (OSError, subprocess.TimeoutExpired):
            return ""
        return done.stdout.strip() if done.returncode == 0 else ""

    def run(self, what, *argv, **env):
        # stdout is what the shell evals, so an installer's chatter goes to the log.
        try:
            log = self.log.fileno()
        except (OSError, ValueError):
            log = subprocess.DEVNULL
        if subprocess.run(argv, env={**self.env, **env}, stdout=log, stderr=log).returncode:
            raise DepError(f"{what} failed (above)")

    def asset(self, tool, key=None):
        pin = self.pins[tool]
        key = key or self.pins["arch"]
        if key not in pin:
            raise DepError(f"no pinned {tool} for this machine ({key}); install {tool} yourself and re-run")
        return pin["version"], pin[key]

    def fetch(self, asset):
        self.say(f"downloading {asset['url']}")
        try:
            with urllib.request.urlopen(asset["url"], timeout=600) as r:
                data = r.read()
        except OSError as e:
            raise DepError(f"couldn't download {asset['url']} ({e}). Check the internet connection.") from None
        got = hashlib.sha256(data).hexdigest()
        if got != asset["sha256"]:
            raise DepError(f"checksum mismatch for {asset['url']}: expected {asset['sha256']}, got {got}. "
                           "Nothing was installed.")
        return data

    def unpack(self, folder, fill):
        """Builds `folder` under another name first, so an interrupted run is redone."""
        folder.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=folder.parent) as tmp:
            made = fill(Path(tmp))
            shutil.rmtree(folder, ignore_errors=True)
            made.rename(folder)

    # ------------------------------------------------------------------- tools

    def ensure(self, name):
        tools = {"node": self.node, "pi": self.pi, "cargo": self.cargo, "hf": self.hf,
                 "tomli": self.tomli, "llama-server": self.llama_server}
        if name not in tools:
            raise DepError(f"unknown tool: {name}")
        tools[name]()

    def node(self, need_npm=False):
        found = self.which("node")
        said = self.output(found, "--version") if found else ""
        if found and (version(said) or (0,)) >= NODE_MIN and (self.which("npm") or not need_npm):
            return
        number, asset = self.asset("node")
        folder = self.tools / f"node-{number}"
        if not (folder / "bin/node").exists():
            wanted = ".".join(map(str, NODE_MIN))
            if not found:
                why = "no node on PATH"
            elif (version(said) or (0,)) >= NODE_MIN:
                why = f"{found} has no npm next to it"
            else:
                why = f"{found} is {said or 'not runnable'}, Pi needs {wanted} or newer"
            self.say(f"{why}; installing Node {number} for Kyber only")
            data = self.fetch(asset)

            def fill(tmp):
                with tarfile.open(fileobj=io.BytesIO(data), mode="r:xz") as tar:
                    if hasattr(tarfile, "data_filter"):
                        tar.extractall(tmp, filter="tar")
                    else:
                        tar.extractall(tmp)  # the checksum above is what makes this safe
                return next(tmp.iterdir())

            self.unpack(folder, fill)
            self.done(f"Node {number}", folder)
        self.prepend(folder / "bin")

    def pi(self):
        self.node()
        named = self.env.get("KYBER_PI_BIN")
        if named:
            if not self.which(named):
                raise DepError(f"KYBER_PI_BIN is {named}, which isn't there")
            return
        if self.which("pi"):
            return
        self.node(need_npm=True)
        number = self.pins["pi"]["version"]
        folder = self.tools / f"pi-{number}"
        if not (folder / "bin/pi").exists():
            self.run("npm install of Pi", self.which("npm"), "install", "-g", "--prefix", str(folder),
                     "--cache", str(self.cache / "npm"), f"@earendil-works/pi-coding-agent@{number}")
            self.done(f"Pi {number}", folder)
        self.prepend(folder / "bin")

    def cargo(self):
        if not (self.which("cc") or self.which("gcc")):
            raise DepError(f"no C compiler, which building Kyber's Rust tools needs. Run: {BUILD_ESSENTIAL}")
        wanted = ".".join(map(str, CARGO_MIN))
        found = self.which("cargo")
        for cargo in (found, self.home / ".cargo/bin/cargo"):
            if not cargo or not Path(cargo).exists():
                continue
            if (version(self.output(str(cargo), "--version")) or (0,)) >= CARGO_MIN:
                if str(cargo) != found:
                    self.prepend(Path(cargo).parent)
                return
        number, asset = self.asset("rust")
        toolchain = self.pins["rust"]["toolchain"]
        root = self.tools / "rust"
        self.env.update(RUSTUP_HOME=str(root / "rustup"), CARGO_HOME=str(root / "cargo"))
        cargo = root / "cargo/bin/cargo"
        self.prepend(cargo.parent)
        if cargo.exists() and (version(self.output(str(cargo), "--version")) or (0,)) >= CARGO_MIN:
            return
        old = self.output(found, "--version") if found else ""
        self.say(f"{old or 'no usable cargo'} (Kyber needs {wanted}+); installing Rust {toolchain} for Kyber only")
        data = self.fetch(asset)
        root.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            init = Path(tmp) / "rustup-init"
            init.write_bytes(data)
            init.chmod(0o755)
            self.run("rustup-init", str(init), "-y", "--no-modify-path", "--profile", "minimal",
                     "--default-toolchain", toolchain)
        self.done(f"Rust {toolchain} (rustup {number})", root)

    def uv(self):
        number, asset = self.asset("uv")
        folder = self.tools / f"uv-{number}"
        if not (folder / "uv").exists():
            data = self.fetch(asset)

            def fill(tmp):
                with zipfile.ZipFile(io.BytesIO(data)) as z:
                    (tmp / "uv").write_bytes(z.read(f"uv-{number}.data/scripts/uv"))
                (tmp / "uv").chmod(0o755)
                out = tmp / "uv-dir"
                out.mkdir()
                (tmp / "uv").rename(out / "uv")
                return out

            self.unpack(folder, fill)
            self.done(f"uv {number}", folder)
        return folder / "uv"

    def hf(self):
        if self.which("hf"):
            return
        for folder in (self.home / ".local/bin", self.tools / "bin"):
            if (folder / "hf").exists():
                self.prepend(folder)
                return
        number = self.pins["hf"]["version"]
        folder = self.tools / "bin"
        self.run("installing hf", str(self.uv()), "tool", "install", f"huggingface_hub=={number}",
                 UV_TOOL_DIR=str(self.tools / "uv-tools"), UV_TOOL_BIN_DIR=str(folder),
                 UV_CACHE_DIR=str(self.cache / "uv"), UV_PYTHON=sys.executable, UV_NO_MODIFY_PATH="1")
        self.done(f"hf (huggingface_hub {number})", folder)
        self.prepend(folder)

    def tomli_dir(self) -> Path:
        number, asset = self.asset("tomli", "any")
        folder = self.tools / f"tomli-{number}"
        if not (folder / "tomli/__init__.py").exists():
            data = self.fetch(asset)

            def fill(tmp):
                out = tmp / "site"
                with zipfile.ZipFile(io.BytesIO(data)) as z:
                    z.extractall(out)
                return out

            self.unpack(folder, fill)
            self.done(f"tomli {number} (TOML reader for Python < 3.11)", folder)
        return folder

    def tomli(self):
        if sys.version_info < (3, 11):
            self.tomli_dir()

    def llama_server(self):
        named = self.env.get("LLAMA_SERVER") or "llama-server"
        if self.which(named):
            return
        if named != "llama-server":
            raise DepError(f"LLAMA_SERVER is {named}, which isn't there")
        places = [self.home / "llama.cpp/build/bin", self.home / "llama.cpp", self.home / ".local/bin",
                  Path("/usr/local/bin"), Path("/opt/llama.cpp/build/bin")]
        places += sorted(self.home.glob("llama*/build/bin")) + sorted(self.home.glob("llama-*"))
        for folder in places:
            binary = folder / "llama-server"
            if binary.is_file() and os.access(binary, os.X_OK):
                self.env["LLAMA_SERVER"] = str(binary)
                return
        cuda = self.which("nvidia-smi")
        apt = "git cmake build-essential" + (" nvidia-cuda-toolkit" if cuda else "")
        raise DepError(
            "llama-server isn't on this machine (or point LLAMA_SERVER at it). To build it, run: "
            f"sudo apt-get install -y {apt} && git clone https://github.com/ggml-org/llama.cpp ~/llama.cpp && "
            f"cmake -S ~/llama.cpp -B ~/llama.cpp/build{' -DGGML_CUDA=ON' if cuda else ''} && "
            "cmake --build ~/llama.cpp/build -j --target llama-server")

    def exports(self, before) -> str:
        return "".join(f"export {k}={shlex.quote(v)}\n" for k, v in self.env.items() if before.get(k) != v)


def main(argv, env=None) -> int:
    if len(argv) < 2 or argv[0] != "ensure":
        print(__doc__, file=sys.stderr)
        return 2
    deps = Deps(env=env)
    before = dict(deps.env)
    try:
        for name in argv[1:]:
            deps.ensure(name)
    except DepError as e:
        print(f"   stop {e}", file=sys.stderr)
        return 1
    sys.stdout.write(deps.exports(before))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
