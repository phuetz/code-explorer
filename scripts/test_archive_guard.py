import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('guard', Path(__file__).with_name('check-publication.py'))
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)

class ArchiveGuardTests(unittest.TestCase):
    def test_archive_inside_checkout_does_not_scan_parent(self):
        base = Path(__file__).resolve().parents[1] / '_qa'
        base.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=base) as temp:
            root = Path(temp)
            (root / 'sample.rs').write_text('fn sample() {}')
            (root / 'target').mkdir()
            (root / 'target' / 'cache').write_text('generated')
            self.assertEqual(guard.source_paths(root), [Path('sample.rs')])

    def test_symlinks_are_returned_for_rejection_without_following(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'link').symlink_to(root.parent, target_is_directory=True)
            self.assertEqual(guard.source_paths(root), [Path('link')])

if __name__ == '__main__':
    unittest.main()
