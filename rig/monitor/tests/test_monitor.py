import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import kyber_monitor as km  # noqa: E402

SMI = """0, Tesla V100-SXM2-32GB, 45, 50, 1200, 32768, 3, 16, 0, 0, 550.54.15
1, Tesla V100-SXM2-32GB, 86, [N/A], 32000, 32768, 1, 8, 3, 1, 550.54.15
"""

CFG = {
    "gpu": {"expected_count": 2},
    "thresholds": {"pcie_width_min": 16, "pcie_gen_min": 3},
    "pins": {"driver": "550.54.15"},
    "endpoint": {"base_url": "http://x/v1", "expected_models": ["qwen-27b"]},
}


class ParseTests(unittest.TestCase):
    def test_parse_smi(self):
        g0, g1 = km.parse_smi_csv(SMI)
        self.assertEqual(g0.hbm_temp_c, 50)
        self.assertIsNone(g1.hbm_temp_c)
        self.assertEqual(g1.pcie_width, 8)
        self.assertAlmostEqual(g1.vram_pct, 97.66, places=1)

    def test_nvcc(self):
        self.assertEqual(km.parse_nvcc_version("Cuda compilation tools, release 12.9, V12.9.86"), "12.9")


class CheckTests(unittest.TestCase):
    def setUp(self):
        self.snap = km.Snapshot(gpus=km.parse_smi_csv(SMI), disks={"/": 50.0}, models=["other"])

    def keys(self, alerts):
        return {a.key: a.level for a in alerts}

    def test_bad_gpu_flags(self):
        k = self.keys(km.check(self.snap, CFG))
        self.assertEqual(k["gpu1:temp"], "crit")
        self.assertEqual(k["gpu1:ecc_unc"], "crit")
        self.assertEqual(k["gpu1:ecc_cor"], "warn")
        self.assertEqual(k["gpu1:pcie"], "warn")
        self.assertEqual(k["gpu1:pciegen"], "warn")   # gen 1 while VRAM > 50%
        self.assertEqual(k["gpu1:vram"], "warn")
        self.assertEqual(k["endpoint:model:qwen-27b"], "warn")
        self.assertNotIn("gpu0:temp", k)
        self.assertNotIn("pin:driver", k)

    def test_endpoint_down_and_count(self):
        self.snap.models = None
        self.snap.gpus = self.snap.gpus[:1]
        k = self.keys(km.check(self.snap, CFG))
        self.assertEqual(k["endpoint:down"], "crit")
        self.assertEqual(k["gpu:count"], "crit")

    def test_driver_pin(self):
        cfg = dict(CFG, pins={"driver": "535.0"})
        self.assertIn("pin:driver", self.keys(km.check(self.snap, cfg)))


class DedupTests(unittest.TestCase):
    def test_fires_once_then_clears(self):
        a = km.Alert("gpu0:temp", "warn", "hot")
        fired, cleared = km.diff_alerts({}, [a])
        self.assertEqual(fired, [a])
        active = {a.key: f"{a.level}|{a.message}"}
        self.assertEqual(km.diff_alerts(active, [a]), ([], []))
        self.assertEqual(km.diff_alerts(active, []), ([], ["gpu0:temp"]))

    def test_escalation_refires(self):
        active = {"gpu0:temp": "warn|hot"}
        b = km.Alert("gpu0:temp", "crit", "hotter")
        self.assertEqual(km.diff_alerts(active, [b])[0], [b])


if __name__ == "__main__":
    unittest.main()
