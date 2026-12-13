#!/usr/bin/env python3
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import types
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]


def load_notify():
    dbus = types.ModuleType("dbus")
    dbus.SessionBus = lambda: None
    dbus.SystemBus = lambda: None
    dbus.Interface = lambda obj, interface: obj
    dbus.Byte = int
    mainloop = types.ModuleType("dbus.mainloop")
    glib = types.ModuleType("dbus.mainloop.glib")
    glib.DBusGMainLoop = lambda **kwargs: None
    mainloop.glib = glib
    dbus.mainloop = mainloop
    gi = types.ModuleType("gi")
    repository = types.ModuleType("gi.repository")
    repository.GLib = types.SimpleNamespace(MainLoop=lambda: None)
    gi.repository = repository
    modules = {"dbus": dbus, "dbus.mainloop": mainloop, "dbus.mainloop.glib": glib, "gi": gi, "gi.repository": repository}
    with patch.dict(sys.modules, modules):
        spec = importlib.util.spec_from_file_location("usbguard_notify", ROOT / "modules/security/usbguard/notify.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


class NotifyTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.rules = Path(self.directory.name) / "allowed.rules"
        self.environment = patch.dict(os.environ, {"USBGUARD_RULES_FILE": str(self.rules), "USBGUARD_ALLOW_BROAD_RULES": "0"})
        self.environment.start()
        self.notify = load_notify()
        self.notify.pending = {1: (7, {"id": "ABCD:1234", "serial": "S-1", "name": "Test device"})}

    def tearDown(self):
        self.environment.stop()
        self.directory.cleanup()

    def test_unknown_action_is_ignored(self):
        with patch.object(self.notify.subprocess, "run") as run, patch.object(self.notify, "show") as show:
            self.notify.on_action(1, "default")
            self.notify.on_action(1, "arbitrary")
        run.assert_not_called()
        show.assert_not_called()
        self.assertIn(1, self.notify.pending)

    def test_temporary_allow_checks_exit_and_removes_pending(self):
        with patch.object(self.notify.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)) as run, patch.object(self.notify, "show") as show:
            self.notify.on_action(1, "allow")
        run.assert_called_once_with(["usbguard", "allow-device", "7"], check=True, capture_output=True, text=True)
        show.assert_not_called()
        self.assertNotIn(1, self.notify.pending)
        self.assertFalse(self.rules.exists())

    def test_failed_allow_never_writes_or_reports_success(self):
        error = subprocess.CalledProcessError(1, ["usbguard"], stderr="denied")
        with patch.object(self.notify.subprocess, "run", side_effect=error), patch.object(self.notify, "show") as show:
            self.notify.on_action(1, "allow-permanent")
        self.assertFalse(self.rules.exists())
        self.assertIn(1, self.notify.pending)
        self.assertEqual(show.call_args.args[0], "USB-устройство не разрешено")

    def test_permanent_rule_uses_serial_and_is_deduplicated(self):
        with patch.object(self.notify.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)), patch.object(self.notify, "show") as show:
            self.notify.on_action(1, "allow-permanent")
            self.notify.pending[2] = (8, {"id": "ABCD:1234", "serial": "S-1", "name": "Test device"})
            self.notify.on_action(2, "allow-permanent")
        self.assertEqual(self.rules.read_text().splitlines(), ['allow id abcd:1234 serial "S-1" # Test device'])
        self.assertEqual(self.rules.stat().st_mode & 0o777, 0o600)
        self.assertEqual(show.call_args.args[0], "Добавлено в белый список")

    def test_existing_rules_permissions_and_symlink(self):
        self.rules.write_text("# existing\n")
        self.rules.chmod(0o644)
        self.notify.remember({"id": "1234:5678", "serial": "S-1"})
        self.assertEqual(self.rules.stat().st_mode & 0o777, 0o600)
        self.assertIn('allow id 1234:5678 serial "S-1"', self.rules.read_text())
        target = Path(self.directory.name) / "target"
        target.write_text("untouched")
        self.rules.unlink()
        self.rules.symlink_to(target)
        with self.assertRaises(OSError):
            self.notify.remember({"id": "1234:5678", "serial": "S-2"})
        self.assertEqual(target.read_text(), "untouched")

    def test_hash_is_used_when_serial_missing(self):
        self.assertEqual(self.notify.rule_for({"id": "1234:5678", "hash": "abc123"}), 'allow id 1234:5678 hash "abc123"')

    def test_broad_rule_requires_opt_in(self):
        self.notify.pending[1] = (7, {"id": "1234:5678", "name": "Test"})
        with patch.object(self.notify.subprocess, "run") as run, patch.object(self.notify, "show") as show:
            self.notify.on_action(1, "allow-permanent")
        run.assert_not_called()
        self.assertIn(1, self.notify.pending)
        self.assertIn("все устройства", show.call_args.args[1])
        self.notify.ALLOW_BROAD = True
        self.assertEqual(self.notify.rule_for({"id": "1234:5678"}), "allow id 1234:5678")

    def test_invalid_id_and_control_characters_are_rejected(self):
        with self.assertRaises(ValueError):
            self.notify.rule_for({"id": "not-an-id"})
        with self.assertRaises(ValueError):
            self.notify.rule_for({"id": "1234:5678", "serial": "bad\nvalue"})

    def test_presence_and_closed_signals(self):
        with patch.object(self.notify, "show", return_value=9) as show:
            self.notify.on_presence(3, 1, 1, "", {"id": "1234:5678", "name": "Device"})
            self.notify.on_presence(4, 2, 1, "", {"id": "1234:5678"})
            self.notify.on_presence(5, 1, 0, "", {"id": "1234:5678"})
        self.assertEqual(show.call_count, 1)
        self.assertEqual(self.notify.pending[9][0], 3)
        self.notify.on_closed(9, 1)
        self.assertNotIn(9, self.notify.pending)


if __name__ == "__main__":
    unittest.main()
