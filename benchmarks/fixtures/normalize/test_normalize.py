import unittest

from normalize import normalize_tags


class Tests(unittest.TestCase):
    def test_normalize(self) -> None:
        assert normalize_tags([" A ", "b", "a", "", " B "]) == ["a", "b"]

    def test_empty(self) -> None:
        assert normalize_tags([]) == []
