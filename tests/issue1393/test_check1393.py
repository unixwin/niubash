import unittest
from check1393 import classify

class Check(unittest.TestCase):
    def test_reported_disagreement(self):
        self.assertEqual(classify("-rw-r--r--\r\n644\r\nx=0"),
                         dict(ls_matches_stat=True, test_matches_mode=False))

    def test_consistent(self):
        self.assertTrue(all(classify("-rw-r--r--\n644\nx=1").values()))

    def test_listing_mismatch(self):
        self.assertFalse(classify("-rw-rw-rw-\n644\nx=1")["ls_matches_stat"])

    def test_incomplete(self):
        for value in ("", "644\nx=1", "-rw-r--r--\n644\nx=2"):
            with self.assertRaises(ValueError):
                classify(value)
