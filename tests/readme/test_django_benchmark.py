import re
import unittest
from pathlib import Path


class DjangoBenchmarkTest(unittest.TestCase):
    def test_django_row_reports_measured_total_and_context(self):
        readme = (Path(__file__).resolve().parents[2] / "README.md").read_text()
        row = next(line for line in readme.splitlines() if re.match(r"\| \[django\]", line))
        self.assertIn("2,863", row)
        self.assertIn("1,268.6 s", row)
        self.assertNotIn("41 s", row)
        self.assertIn("1,251.9 s", readme)
        self.assertIn("overlap", readme.lower())


if __name__ == "__main__":
    unittest.main()
