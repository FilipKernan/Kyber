"""Tests for scripts/kyber_deps.py. Downloads are file:// fakes; nothing leaves the machine."""
import contextlib
import hashlib
import io
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import kyber_deps as kd  # noqa: E402


def script(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"#!/bin/sh\n{body}\n")
    path.chmod(0o755)
    return path


class Fixture(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        self.home = self.tmp / "home"
        self.env = {"PATH": str(self.bin), "HOME": str(self.home), "XDG_STATE_HOME": str(self.tmp / "state"),
                    "XDG_CACHE_HOME": str(self.tmp / "cache")}
        self.tools = self.tmp / "state/kyber/tools"
        self.log = io.StringIO()

    def asset(self, name, data):
        path = self.tmp / name
        path.write_bytes(data)
        return {"url": path.as_uri(), "sha256": hashlib.sha256(data).hexdigest()}

    def tarball(self, name, files):
        out = io.BytesIO()
        with tarfile.open(fileobj=out, mode="w:xz") as tar:
            for path, body in files.items():
                data = f"#!/bin/sh\n{body}\n".encode()
                info = tarfile.TarInfo(path)
                info.size, info.mode = len(data), 0o755
                tar.addfile(info, io.BytesIO(data))
        return self.asset(name, out.getvalue())

    def wheel(self, name, files):
        out = io.BytesIO()
        with zipfile.ZipFile(out, "w") as z:
            for path, body in files.items():
                z.writestr(path, body)
        return self.asset(name, out.getvalue())

    def deps(self, **pins):
        return kd.Deps(env=self.env, pins=dict(kd.PINS, arch="x86_64", **pins), log=self.log)


class NodeTests(Fixture):
    def node_pin(self):
        return {"version": "24.24.0", "x86_64": self.tarball("node.tar.xz", {
            "node-v24.24.0-linux-x64/bin/node": "echo v24.24.0",
            "node-v24.24.0-linux-x64/bin/npm": "exit 0"})}

    def test_missing_node_is_said_to_be_missing_and_installed(self):
        d = self.deps(node=self.node_pin())
        d.ensure("node")
        here = self.tools / "node-24.24.0/bin"
        self.assertEqual(d.env["PATH"].split(":")[0], str(here))
        self.assertTrue((here / "node").exists())
        self.assertIn("no node on PATH", self.log.getvalue())
        self.assertNotIn("v0", self.log.getvalue())
        self.assertEqual(len(d.installed), 1)

    def test_old_node_is_named_and_left_alone(self):
        old = script(self.bin / "node", "echo v18.0.0")
        script(self.bin / "npm", "exit 0")
        d = self.deps(node=self.node_pin())
        d.ensure("node")
        self.assertIn("v18.0.0", self.log.getvalue())
        self.assertEqual(old.read_text(), "#!/bin/sh\necho v18.0.0\n")
        self.assertTrue((self.tools / "node-24.24.0/bin/node").exists())

    def test_good_node_is_used_as_it_is(self):
        script(self.bin / "node", "echo v22.19.0")
        script(self.bin / "npm", "exit 0")
        d = self.deps(node=self.node_pin())
        d.ensure("node")
        self.assertEqual((d.env["PATH"], d.installed), (str(self.bin), []))

    def test_second_run_downloads_nothing(self):
        pin = self.node_pin()
        self.deps(node=pin).ensure("node")
        (self.tmp / "node.tar.xz").unlink()
        again = self.deps(node=pin)
        again.ensure("node")
        self.assertEqual(again.installed, [])
        self.assertTrue(again.env["PATH"].startswith(str(self.tools / "node-24.24.0/bin")))

    def test_wrong_checksum_installs_nothing(self):
        pin = self.node_pin()
        pin["x86_64"]["sha256"] = "0" * 64
        with self.assertRaisesRegex(kd.DepError, "checksum"):
            self.deps(node=pin).ensure("node")
        self.assertFalse((self.tools / "node-24.24.0").exists())


class CargoTests(Fixture):
    def rustup_pin(self):
        init = ('/bin/mkdir -p "$CARGO_HOME/bin"\n'
                'echo "$@" > "$CARGO_HOME/args"\n'
                'printf \'#!/bin/sh\\necho cargo 1.101.0\\n\' > "$CARGO_HOME/bin/cargo"\n'
                '/bin/chmod 755 "$CARGO_HOME/bin/cargo"')
        return {"version": "1.29.4", "toolchain": "1.101.0",
                "x86_64": self.asset("rustup-init", f"#!/bin/sh\n{init}\n".encode())}

    def test_missing_cargo_is_installed_without_touching_the_shell_profile(self):
        script(self.bin / "cc", "exit 0")
        d = self.deps(rust=self.rustup_pin())
        d.ensure("cargo")
        self.assertEqual(d.env["CARGO_HOME"], str(self.tools / "rust/cargo"))
        self.assertEqual(d.env["RUSTUP_HOME"], str(self.tools / "rust/rustup"))
        self.assertTrue(d.env["PATH"].startswith(str(self.tools / "rust/cargo/bin")))
        self.assertIn("--no-modify-path", (self.tools / "rust/cargo/args").read_text())

    def test_rustup_cargo_that_is_only_off_path_is_used(self):
        script(self.bin / "cc", "exit 0")
        script(self.home / ".cargo/bin/cargo", "echo cargo 1.90.0")
        d = self.deps()
        d.ensure("cargo")
        self.assertEqual(d.env["PATH"].split(":")[0], str(self.home / ".cargo/bin"))
        self.assertEqual(d.installed, [])

    def test_cargo_too_old_to_build_kyber_is_not_used(self):
        script(self.bin / "cc", "exit 0")
        script(self.bin / "cargo", "echo cargo 1.75.0")
        d = self.deps(rust=self.rustup_pin())
        d.ensure("cargo")
        self.assertIn("1.75.0", self.log.getvalue())
        self.assertTrue(d.env["PATH"].startswith(str(self.tools / "rust/cargo/bin")))

    def test_no_c_compiler_gives_the_command_to_run(self):
        with self.assertRaisesRegex(kd.DepError, "sudo apt-get install -y build-essential"):
            self.deps(rust=self.rustup_pin()).ensure("cargo")


class OtherToolTests(Fixture):
    def test_pi_is_installed_into_kybers_folder(self):
        script(self.bin / "node", "echo v24.0.0")
        script(self.bin / "npm", 'echo "$@" >"$HOME.npm"\n'
               'while [ "$1" != --prefix ]; do shift; done\n'
               '/bin/mkdir -p "$2/bin"; printf "#!/bin/sh\\n" >"$2/bin/pi"; /bin/chmod 755 "$2/bin/pi"')
        d = self.deps()
        d.ensure("pi")
        here = self.tools / f"pi-{kd.PINS['pi']['version']}/bin"
        self.assertTrue(d.env["PATH"].startswith(str(here)))
        self.assertIn(f"@earendil-works/pi-coding-agent@{kd.PINS['pi']['version']}",
                      Path(f"{self.home}.npm").read_text())

    def test_hf_is_installed_with_a_pinned_uv(self):
        uv = ('#!/bin/sh\necho "$@" >"$UV_TOOL_BIN_DIR.args"\n/bin/mkdir -p "$UV_TOOL_BIN_DIR"\n'
              'printf "#!/bin/sh\\n" >"$UV_TOOL_BIN_DIR/hf"; /bin/chmod 755 "$UV_TOOL_BIN_DIR/hf"\n')
        pin = {"version": "0.14.0", "x86_64": self.wheel("uv.whl", {"uv-0.14.0.data/scripts/uv": uv})}
        d = self.deps(uv=pin)
        d.ensure("hf")
        here = self.tools / "bin"
        self.assertTrue(d.env["PATH"].startswith(str(here)))
        self.assertIn(f"huggingface_hub=={kd.PINS['hf']['version']}", Path(f"{here}.args").read_text())

    def test_tomli_is_unpacked_where_kyber_can_import_it(self):
        pin = {"version": "2.5.0", "any": self.wheel("tomli.whl", {"tomli/__init__.py": "x = 1\n"})}
        here = self.deps(tomli=pin).tomli_dir()
        self.assertTrue((Path(here) / "tomli/__init__.py").is_file())
        self.assertTrue(str(here).startswith(str(self.tools)))

    def test_llama_server_built_but_not_on_path_is_found(self):
        built = script(self.home / "llama.cpp/build/bin/llama-server", "exit 0")
        d = self.deps()
        d.ensure("llama-server")
        self.assertEqual(d.env["LLAMA_SERVER"], str(built))

    def test_missing_llama_server_gives_one_command(self):
        with self.assertRaises(kd.DepError) as e:
            self.deps().ensure("llama-server")
        self.assertIn("cmake --build", str(e.exception))

    def test_a_llama_server_you_named_is_not_swapped_for_another(self):
        script(self.home / "llama.cpp/build/bin/llama-server", "exit 0")
        self.env["LLAMA_SERVER"] = "/nowhere/llama-server"
        with self.assertRaisesRegex(kd.DepError, "/nowhere/llama-server"):
            self.deps().ensure("llama-server")

    def test_command_line_prints_exports_the_shell_can_eval(self):
        built = script(self.home / "llama.cpp/build/bin/llama-server", "exit 0")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(kd.main(["ensure", "llama-server"], env=self.env), 0)
        self.assertEqual(out.getvalue(), f"export LLAMA_SERVER={built}\n")


if __name__ == "__main__":
    unittest.main()
