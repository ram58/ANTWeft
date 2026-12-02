import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import antweft  # noqa: E402


class RuntimeTests(unittest.TestCase):
    def test_hierarchy(self):
        self.assertTrue(issubclass(antweft.NativeError, antweft.AntweftError))
        self.assertTrue(issubclass(antweft.RustPanic, antweft.AntweftError))

    def test_rust_panic_names_file_and_line(self):
        e = antweft.RustPanic("index out of bounds", file="fast.rs", line=7)
        self.assertEqual(str(e), "index out of bounds (fast.rs:7)")
        self.assertEqual((e.file, e.line), ("fast.rs", 7))

    def test_go_panic_is_a_sibling_of_rust_panic(self):
        e = antweft.GoPanic("index out of range [7] with length 3", file="geo.go", line=12)
        self.assertEqual(str(e), "index out of range [7] with length 3 (geo.go:12)")
        self.assertTrue(issubclass(antweft.GoPanic, antweft.AntweftError))
        self.assertFalse(issubclass(antweft.GoPanic, antweft.RustPanic))

    def test_rust_panic_without_location(self):
        self.assertEqual(str(antweft.RustPanic("boom")), "boom")

    def test_catchable_as_one_family(self):
        with self.assertRaises(antweft.AntweftError):
            raise antweft.RustPanic("boom")


if __name__ == "__main__":
    unittest.main()
