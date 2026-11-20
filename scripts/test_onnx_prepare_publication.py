"""Safety checks for preparing the Linux CLI's precompiled diagnostics."""
import importlib.util
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
PREFIX = b'/home/' + b'runner/work/ort-artifacts/ort-artifacts/onnxruntime/'


def module():
    spec = importlib.util.spec_from_file_location('prepare_onnx', ROOT / 'scripts/prepare-onnx-release.py')
    instance = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(instance)
    return instance


@unittest.skipUnless(shutil.which('cc') and __import__('sys').platform.startswith('linux'), 'Linux ELF compiler required')
class PrepareOnnxTests(unittest.TestCase):
    def compile(self, root, value, *, executable_section=False):
        src = root / 'fixture.c'; out = root / 'fixture'
        escaped = ''.join('\\x%02x' % b for b in value)
        if executable_section:
            data = ','.join(str(b) for b in value)
            source = f'__asm__(".section .text\\n.byte {data}\\n"); int main(void){{return 0;}}'
        else:
            source = f'#include <stdio.h>\nconst char *p="{escaped}"; int main(void){{puts(p);return 0;}}'
        src.write_text(source)
        subprocess.run(['cc', str(src), '-o', str(out)], check=True, capture_output=True)
        return out

    def test_linux_workflow_prepares_before_packaging(self):
        workflow=(ROOT / '.github/workflows/release.yml').read_text()
        self.assertLess(workflow.index('scripts/prepare-release-binary.py'), workflow.index('name: Package (unix)'))
        preparation = (ROOT / 'scripts/prepare-release-binary.py').read_text()
        self.assertIn("native['validate_diagnostics'](data)", preparation)
        self.assertIn('--reject-emails', workflow)

    def test_remaps_only_diagnostic_strings_and_preserves_execution(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); binary=self.compile(root,PREFIX+b'core/session/file.cc'); old=binary.read_bytes(); out=root/'portable'
            self.assertIn(PREFIX, old)
            count=module().prepare(binary,out, network_only=True)
            self.assertEqual(count,1); self.assertEqual(binary.read_bytes(),old)
            self.assertEqual(len(out.read_bytes()),len(old)); self.assertNotIn(PREFIX,out.read_bytes())
            self.assertEqual(subprocess.run([str(out)],capture_output=True).returncode,0)
            self.assertIn(b'/build/',subprocess.check_output([str(out)]))
            with self.assertRaises(FileExistsError):module().prepare(binary,out, network_only=True)

    def test_rejects_overlapping_executable_section(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder); binary=self.compile(root,PREFIX+b'core/file.cc\0',executable_section=True)
            data=bytearray(binary.read_bytes()); location=data.index(PREFIX)
            shoff=struct.unpack_from('<Q',data,40)[0]; size,count=struct.unpack_from('<HH',data,58)
            for i in range(count):
                pos=shoff+i*size; kind,flags=struct.unpack_from('<IQ',data,pos+4)
                if kind==1 and flags & 2 and not flags & 5:
                    struct.pack_into('<QQ',data,pos+24,location,len(PREFIX)+20)
                    break
            else:self.fail('No read-only section found')
            binary.write_bytes(data);output=root/'refused'
            with self.assertRaises(ValueError):module().prepare(binary,output, network_only=True)
            self.assertFalse(output.exists())

    def test_rejects_other_user_paths(self):
        with tempfile.TemporaryDirectory() as folder:
            root=Path(folder)
            binary=self.compile(root,PREFIX+b'core/file.cc\0'+b'/home/'+b'otheruser/private')
            output=root/'refused'
            with self.assertRaises(ValueError):module().prepare(binary,output, network_only=True)
            self.assertFalse(output.exists())

    def test_rejects_non_source_and_executable_section(self):
        for data, executable in [(PREFIX+b'not-a-source',False),(PREFIX+b'core/file.cc\0',True)]:
            with self.subTest(executable=executable), tempfile.TemporaryDirectory() as folder:
                root=Path(folder); binary=self.compile(root,data,executable_section=executable); out=root/'portable'
                with self.assertRaises(ValueError):module().prepare(binary,out, network_only=True)
                self.assertFalse(out.exists())
