import asyncio
import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

PAPERS = Path(__file__).resolve().parent.parent / "servers" / "papers"
sys.path.insert(0, str(PAPERS))
from store import LocalStore, Paper, open_store, paper_id_for  # noqa: E402

HAVE_MCP = importlib.util.find_spec("mcp") is not None


class StoreTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.store = LocalStore(self.dir.name)

    def tearDown(self):
        self.dir.cleanup()

    def test_ids(self):
        self.assertEqual(paper_id_for("x", "https://arxiv.org/abs/2401.01234v2"), "arxiv-2401.01234")
        self.assertTrue(paper_id_for("Some Title", "").startswith("p-"))

    def test_add_is_idempotent(self):
        p, created = self.store.add(Paper(id="", title="LIO-SAM", url="https://arxiv.org/abs/2007.00258"))
        self.assertTrue(created)
        again, created = self.store.add(Paper(id="", title="changed", url="https://arxiv.org/abs/2007.00258"))
        self.assertFalse(created)
        self.assertEqual(again.title, "LIO-SAM")

    def test_search_ranks_title_over_abstract(self):
        self.store.add(Paper(id="", title="Factor graphs for SLAM", abstract="smoothing"))
        self.store.add(Paper(id="", title="Something else", abstract="mentions slam once"))
        hits = self.store.search("slam")
        self.assertEqual([h.title for h in hits], ["Factor graphs for SLAM", "Something else"])
        self.assertEqual(self.store.search("   "), [])

    def test_tag_and_bad_id(self):
        p, _ = self.store.add(Paper(id="", title="t"))
        self.assertEqual(self.store.tag(p.id, ["MPC", " ", "mpc"]).tags, ["mpc"])
        self.assertIsNone(self.store.tag("p-missing", ["x"]))
        with self.assertRaises(ValueError):
            self.store.get("../etc/passwd")

    def test_surfsense_not_ready(self):
        with self.assertRaises(NotImplementedError):
            open_store("surfsense")


@unittest.skipUnless(HAVE_MCP, "mcp SDK not installed")
class ServerTest(unittest.TestCase):
    def test_tools_listed_and_callable(self):
        import os
        with tempfile.TemporaryDirectory() as d:
            os.environ["KYBER_PAPERS_DIR"] = d
            import papers_mcp
            papers_mcp._store = None

            async def go():
                names = [t.name for t in await papers_mcp.server.list_tools()]
                self.assertEqual(sorted(names), ["add_paper", "get_paper", "recent_papers", "search_papers", "tag_paper"])
                await papers_mcp.server.call_tool("add_paper", {"title": "Hello SLAM"})
                return await papers_mcp.server.call_tool("search_papers", {"query": "slam"})

            result = asyncio.run(go())
            self.assertIn("Hello SLAM", str(result))


if __name__ == "__main__":
    unittest.main()
