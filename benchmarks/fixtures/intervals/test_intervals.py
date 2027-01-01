import unittest

from intervals import merge_intervals


class Tests(unittest.TestCase):
    def test_merge(self):
        self.assertEqual(merge_intervals([[3, 4], [1, 3], [8, 9]]), [[1, 4], [8, 9]])

    def test_empty(self):
        self.assertEqual(merge_intervals([]), [])

    def test_nested(self):
        self.assertEqual(merge_intervals([[1, 9], [2, 3], [4, 6]]), [[1, 9]])
