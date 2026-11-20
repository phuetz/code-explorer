"""Conserver les octets du diagnostic Windows avant sa réduction par LM Resizer."""
import shutil
import subprocess
import sys


def main():
    destination, executable, *arguments = sys.argv[1:]
    with open(destination, 'wb') as original:
        result = subprocess.run([executable, *arguments], stdout=original, stderr=subprocess.STDOUT)
    with open(destination, 'rb') as original:
        shutil.copyfileobj(original, sys.stdout.buffer)
    return result.returncode


if __name__ == '__main__':
    raise SystemExit(main())
