import unittest

from normalize import normalize_tags


class Tests(unittest.TestCase):
    def test_normalize(self):
        self.assertEqual(normalize_tags([" A ", "b", "a", "", " B "]), ["a", "b"])

    def test_empty(self):
        self.assertEqual(normalize_tags([]), [])
