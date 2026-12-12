import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import render  # noqa: E402

MINI = """
[paths]
data = "~/d"
[defaults]
backend = "docker"
docker_network = false
container_memory = 1024
[bots.a]
mounts = ["data:/data:ro"]
gpu = true
docker_extra_args = ["--shm-size=1g"]
[bots.b]
docker_network = true
"""


def cfg(text):
    with tempfile.NamedTemporaryFile("w", suffix=".toml", delete=False) as f:
        f.write(text)
    return render.load(Path(f.name))


class SandboxTest(unittest.TestCase):
    def test_repo_file(self):
        c = render.load(HERE / "sandboxes.toml")
        for bot in c["bots"]:
            t = render.resolve(c, bot)
            self.assertEqual(t["backend"], "docker")
        self.assertFalse(render.resolve(c, "reporter")["docker_network"])
        self.assertTrue(any(v.endswith(":/repos:ro") for v in render.resolve(c, "reporter")["docker_volumes"]))

    def test_defaults_mounts_gpu(self):
        c = cfg(MINI)
        a = render.resolve(c, "a")
        self.assertEqual(a["docker_volumes"], [os.path.expanduser("~/d") + ":/data:ro"])
        self.assertEqual(a["docker_extra_args"], ["--shm-size=1g", "--gpus=all"])
        self.assertNotIn("gpu", a)
        self.assertNotIn("mounts", a)
        b = render.resolve(c, "b")
        self.assertTrue(b["docker_network"])
        self.assertEqual(b["container_memory"], 1024)
        self.assertNotIn("docker_volumes", b)

    def test_rejects(self):
        for bad in ('mounts = ["nope:/x"]', 'mounts = ["data:rel"]', 'mounts = ["data:/x:wx"]',
                    'docker_extra_args = ["--privileged"]', 'docker_extra_args = ["--network=host"]'):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                render.resolve(cfg(MINI + "[bots.c]\n" + bad + "\n"), "c")
        with self.assertRaises(KeyError):
            render.resolve(cfg(MINI), "zzz")

    def test_yaml_and_cli(self):
        y = render.to_yaml("a", render.resolve(cfg(MINI), "a"))
        self.assertIn('  docker_volumes: ["', y)
        self.assertIn("  docker_network: false", y)
        with tempfile.TemporaryDirectory() as d:
            subprocess.run([sys.executable, str(HERE / "render.py"), "--out", d], check=True, capture_output=True)
            self.assertTrue((Path(d) / "bench.yaml").exists())
            self.assertEqual(len(list(Path(d).glob("*.yaml"))), 8)


if __name__ == "__main__":
    unittest.main()
