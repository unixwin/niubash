"""Replay timed ConPTY chunks through the real screen reader and phase loops."""
import unittest
from pathlib import Path
from unittest.mock import patch

from test_asset_timing_verdict import load_module

gate = load_module()
START = gate.SENT_PROMPT_START + "\r\n"
END = gate.SENT_PROMPT + "\r\n"


class Replay:
    def __init__(self, first, second, echo):
        self.events = [(5, gate.SENT_T0 + "\r\n"), *first]
        self.second = second
        self.echo = echo
        self.ms = 0
        self.running = True

    def perf_counter(self):
        return self.ms / 1000

    monotonic = perf_counter

    def sleep(self, seconds):
        self.ms += round(seconds * 1000)
        # Run the real pump synchronously until this tick's input runs out.
        self.pump()

    def read(self, size):
        if not self.events or self.events[0][0] > self.ms:
            raise EOFError
        return self.events.pop(0)[1]

    def write(self, data):
        if data == "\r":
            self.events.extend((self.ms + dt, text) for dt, text in self.second)
        elif data == "x" and self.echo:
            self.events.insert(0, (self.ms + 5, "x"))
        elif data == "\x7f" and self.echo:
            self.events.insert(0, (self.ms + 5, "\b \b"))
        elif data == "exit\r":
            self.running = False

    def isalive(self):
        return self.running

    def terminate(self):
        self.running = False


def measure(second, first=((20, START + END),), echo=False):
    replay = Replay(first, second, echo)
    with patch.object(gate, "time", replay), patch.object(gate, "PtyProcess") as pty, \
            patch.object(gate.threading, "Thread") as thread:
        pty.spawn.return_value = replay
        def capture_reader(target, daemon):
            replay.pump = target
            return thread.return_value

        thread.side_effect = capture_reader
        return gate.measure_conpty(Path("niu"), Path("rc"), Path("."), {}, 120, 36, 2, .15)


class PromptMarkers(unittest.TestCase):
    def test_previous_end_stays_visible(self):
        fp, rr, *rest = measure([(10, START), (900, END)])
        self.assertEqual((round(fp), round(rr), rest[:2]), (15, 900, ["ok", "ok"]))

    def test_fragmented_end_during_liveness_check(self):
        fp, rr, *rest = measure([(10, START + END)], [
            (20, START[:8]), (25, START[8:]), (400, END[:9]), (705, END[9:])])
        self.assertEqual((round(fp), round(rr), rest[:2]), (700, 10, ["ok", "ok"]))

    def test_missing_or_unpaired_markers_time_out(self):
        for chunks in ([(10, START)], [(10, END)], [(10, "repaint")]):
            with self.subTest(chunks=chunks):
                self.assertEqual(measure(chunks)[1:4], (None, "ok", "timeout"))

    def test_first_end_without_start_times_out(self):
        self.assertEqual(measure([], first=[(20, END)])[:3], (None, None, "timeout"))

    def test_delayed_end_takes_priority_over_probe_echo(self):
        fp, rr, *rest = measure([(10, START), (800, END)],
                               [(20, START), (700, END)], echo=True)
        self.assertEqual((round(fp), round(rr), rest[:3]),
                         (695, 800, ["ok", "ok", ""]))

    def test_aborted_prompt_can_still_echo(self):
        result = measure([(10, START)], echo=True)
        self.assertEqual((round(result[1]), result[3]), (10, "ok"))
        self.assertIn("aborted", result[4])

    def test_output_ending_in_x_is_not_a_reversible_echo(self):
        for text in ("prefix", "x"):
            with self.subTest(text=text):
                result = measure([(10, START), (250, text)])
                self.assertEqual(result[1:4], (None, "ok", "timeout"))

    def test_end_after_probe_grace_still_closes_each_phase(self):
        result = measure([(10, START), (1350, END)],
                         [(20, START), (1350, END)], echo=True)
        self.assertEqual((round(result[0]), round(result[1]), result[2:5]),
                         (1345, 1350, ("ok", "ok", "")))

    def test_background_output_after_undo_keeps_live_editor_evidence(self):
        result = measure([(10, START), (500, "status")],
                         [(20, START), (500, "status")], echo=True)
        self.assertEqual(result[2:4], ("ok", "ok"))
        self.assertEqual((round(result[0]), round(result[1])), (15, 10))
        self.assertIn("aborted", result[4])


if __name__ == "__main__":
    unittest.main()
