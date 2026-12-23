#!/usr/bin/env python3
"""Validate lease helper signing without credentials, using the pinned emulator archive."""
import json
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import unittest

from sign_emulator_helper import HELPER, sign_helper

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(sys.platform == 'darwin', 'Requires macOS codesign')
class SignedHelperTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.contents = Path(self.temporary.name) / 'Contents'
        self.package = self.contents / 'Resources/Emulator'
        self.package.mkdir(parents=True)
        archive = ROOT / json.loads((ROOT / 'bundled-dependencies.json').read_text())['emulator']['archive']
        subprocess.run(['/usr/bin/tar', '-xzf', str(archive), '-C', str(self.package)], check=True)
        self.helper = self.contents / HELPER

    def files(self):
        return {path: path.read_bytes() for path in self.package.rglob('*') if path.is_file()}

    def testSigningEnablesHardenedRuntimeAndChangesNothingElse(self):
        before = self.files()
        sign_helper(self.contents, '-')
        after = self.files()
        self.assertEqual({path for path in after if after[path] != before.get(path)}, {self.helper})
        self.assertEqual(before.keys(), after.keys())
        details = subprocess.run(['/usr/bin/codesign', '-dv', str(self.helper)], check=True, capture_output=True, text=True)
        self.assertIn('runtime', details.stderr)

    @unittest.skipUnless(platform.machine() == 'arm64', 'The lease helper runs on Apple silicon')
    def testSignedHelperStillRuns(self):
        sign_helper(self.contents, '-')
        run = subprocess.run([str(self.helper), 'version'], capture_output=True, text=True, timeout=10)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(json.loads(run.stdout), {'ok': True, 'protocol': 2})

    def testMissingLinkedOrNonExecutableHelperIsRejected(self):
        self.helper.chmod(0o644)
        with self.assertRaisesRegex(ValueError, '0755'):
            sign_helper(self.contents, '-')
        target = self.helper.rename(self.helper.with_name('elsewhere'))
        self.helper.symlink_to(target)
        with self.assertRaisesRegex(ValueError, 'missing'):
            sign_helper(self.contents, '-')
        self.helper.unlink()
        with self.assertRaisesRegex(ValueError, 'missing'):
            sign_helper(self.contents, '-')

    def testAnotherArchitectureIsRejected(self):
        subprocess.run(['/usr/bin/lipo', '/usr/bin/true', '-thin', 'x86_64', '-output', str(self.helper)], check=True)
        self.helper.chmod(0o755)
        with self.assertRaisesRegex(ValueError, 'arm64 only'):
            sign_helper(self.contents, '-')

    def testSigningFailureIsReported(self):
        with self.assertRaises(subprocess.CalledProcessError):
            sign_helper(self.contents, 'ADBuddy deliberately nonexistent test identity')


if __name__ == '__main__':
    unittest.main()
