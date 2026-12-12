import json
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "runner"))
import kyber_zones as kz  # noqa: E402

CASES = json.loads((HERE / "cases.json").read_text())


class ZonesTest(unittest.TestCase):
    def test_parse(self):
        z = kz.parse_zones(CASES["zones_yaml"])
        self.assertEqual(z["default"], "delegate")
        self.assertEqual(z["solution_options"], "off")
        self.assertEqual(len(z["rules"]), 5)

    def test_zone_of(self):
        z = kz.parse_zones(CASES["zones_yaml"])
        for path, want in CASES["zone_cases"]:
            self.assertEqual(kz.zone_of(z, path), want, path)

    def test_example_file(self):
        z = kz.parse_zones((HERE.parent / "zones.example.yaml").read_text())
        self.assertEqual(kz.zone_of(z, "src/control/mpc.cpp"), "own")
        self.assertEqual(kz.zone_of(z, "docs/x.md"), "delegate")

    def test_regions(self):
        for case in CASES["region_cases"]:
            self.assertEqual(kz.regions_preserved(CASES["region_before"], case["after"]), case["broken"])


if __name__ == "__main__":
    unittest.main()
