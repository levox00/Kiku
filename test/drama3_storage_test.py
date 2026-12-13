"""Exercise the actual CPU reader with small synthetic rows on one volume."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "setup"))
import drama3_storage as storage


class StorageTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.model = self.root / "source"
        self.row = b"".join(bytes([i]) * storage.MIB for i in [3, 5, 7])
        self.model.write_bytes(self.row + self.row[::-1])
        self.sources = {(0, 0): (self.model, 0), (0, 1): (self.model, len(self.row))}
        self.dirs = [self.root / str(i) for i in range(2)]
        for p in self.dirs:
            p.mkdir()

    def prepare(self, count):
        with patch.object(storage, "_volume", side_effect=lambda p: p):
            return storage.prepare(self.sources, self.dirs[:count])

    def verify_rows(self, reader):
        with ThreadPoolExecutor(max_workers=6) as pool:
            rows = [bytearray(len(self.row)) for _ in range(2)]
            jobs = [job for i, row in enumerate(rows)
                    for job in reader.submit(pool, (0, i), memoryview(row))]
            for job in jobs:
                job.result()
            self.assertEqual(rows, [self.row, self.row[::-1]])

    def test_one_two_three_drive_layouts(self):
        for count in range(3):
            stripes = self.prepare(count) if count else []
            reader = storage.ExpertReader(self.sources, stripes)
            self.verify_rows(reader)
            self.assertEqual(reader.drives, count + 1)

    def test_corruption_and_missing_file_fall_back_to_original_bytes(self):
        for count in (1, 2):
            paths = self.prepare(count)
            with open(paths[-1], "r+b") as f:
                f.write(b"bad")
            for missing in (False, True):
                if missing:
                    Path(paths[-1]).unlink()
                reader = storage.ExpertReader(self.sources, paths)
                self.verify_rows(reader)
                self.assertEqual(reader.drives, 1)
                self.verify_rows(reader)

    def test_preparation_fails_cleanly(self):
        with self.assertRaises(ValueError):
            storage.prepare(self.sources, self.dirs)
        self.model.write_bytes(b"short")
        with self.assertRaises(OSError):
            self.prepare(2)
        self.assertFalse(list(self.root.rglob("*.stripe")))


if __name__ == "__main__":
    unittest.main()
