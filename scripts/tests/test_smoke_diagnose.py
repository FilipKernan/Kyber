"""Tests for scripts/smoke_diagnose.py: naming why a Hermes smoke test failed."""
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from smoke_diagnose import diagnose, trace  # noqa: E402

CALL = {"role": "assistant", "content": "", "finish_reason": "tool_calls",
        "tool_calls": [{"function": {"name": "terminal", "arguments": '{"command": "uname -a"}'}}]}
RESULT = {"role": "tool", "tool_name": "terminal", "content": "Linux htpc 6.8.0-163-generic x86_64"}


def export(*messages):
    return json.dumps({"id": "s1", "messages": [{"role": "user", "content": "Run uname"}, *messages]}) + "\n"


def said(content, **extra):
    return {"role": "assistant", "content": content, "finish_reason": "stop", **extra}


class DiagnoseTests(unittest.TestCase):
    def test_timeout(self):
        out = diagnose(124, 300, export(CALL))
        self.assertIn("timed out after 300s", out)
        self.assertIn("terminal", out)

    def test_timeout_without_a_session(self):
        self.assertIn("timed out after 300s", diagnose(124, 300, None))

    def test_hermes_error(self):
        self.assertIn("hermes exited with status 2 after 4s", diagnose(2, 4, None))

    def test_empty_reply_after_the_tool_ran(self):
        out = diagnose(0, 41, export(CALL, RESULT, said("", reasoning_content="the kernel is 6.8.0")))
        self.assertIn("ran terminal, then replied with nothing", out)
        self.assertIn("only reasoning", out)
        self.assertIn("6.8.0-163-generic", out)
        self.assertIn("41s", out)

    def test_stopped_after_the_tool_ran(self):
        self.assertIn("no reply after the tool ran", diagnose(0, 9, export(CALL, RESULT)))

    def test_tool_call_written_as_text(self):
        out = diagnose(0, 9, export(said('<tool_call>{"name": "terminal"}</tool_call>')))
        self.assertIn("tool call came out as text", out)

    def test_answered_without_a_tool(self):
        self.assertIn("without calling a tool", diagnose(0, 9, export(said("It is 5.15."))))

    def test_nothing_at_all(self):
        self.assertIn("no tool call and no reply", diagnose(0, 9, export(said(""))))

    def test_wrong_answer(self):
        out = diagnose(0, 9, export(CALL, RESULT, said("The kernel is 5.15.")))
        self.assertIn("answered, but not with what the test expects", out)
        self.assertIn("The kernel is 5.15.", out)

    def test_missing_or_unreadable_export(self):
        for text in (None, "", "not json"):
            self.assertIn("no session export to read", diagnose(0, 9, text))


class TraceTests(unittest.TestCase):
    def test_lists_each_call_with_its_result(self):
        out = trace(export(CALL, RESULT, said("6.8.0")))
        self.assertIn('1. terminal {"command": "uname -a"}', out)
        self.assertIn("-> Linux htpc", out)
        self.assertIn("2 model calls, 1 tool calls", out)
        self.assertNotIn("loop", out)

    def test_the_same_call_three_times_is_a_loop(self):
        out = trace(export(*[CALL, RESULT] * 3, said("6.8.0")))
        self.assertIn("loop: terminal was called 3 times with the same arguments", out)

    def test_many_different_calls_are_flagged_as_long(self):
        calls = [{"role": "assistant", "content": "", "tool_calls": [
            {"function": {"name": "read_file", "arguments": f'{{"offset": {i}}}'}}]} for i in range(9)]
        out = trace(export(*calls, said("done")))
        self.assertIn("10 model calls", out)
        self.assertIn("long: more than 6 model calls", out)

    def test_no_export(self):
        self.assertIn("no session export to read", trace(None))


if __name__ == "__main__":
    unittest.main()
