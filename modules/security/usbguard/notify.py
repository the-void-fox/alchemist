"""Уведомление на каждое заблокированное USB-устройство, с кнопками."""

import os
import re
import stat
import subprocess

import dbus
import dbus.mainloop.glib
from gi.repository import GLib

RULES_FILE = os.environ["USBGUARD_RULES_FILE"]
ALLOW_BROAD = os.environ.get("USBGUARD_ALLOW_BROAD_RULES", "0") == "1"
TARGET_ALLOW = 0
EVENT_INSERT = 1
pending = {}


def notifications():
    bus = dbus.SessionBus()
    obj = bus.get_object("org.freedesktop.Notifications", "/org/freedesktop/Notifications")
    return dbus.Interface(obj, "org.freedesktop.Notifications")


def show(summary, body, actions=(), urgency=1, timeout=-1):
    return notifications().Notify(
        "USBGuard", 0, "drive-removable-media", summary, body,
        list(actions), {"urgency": dbus.Byte(urgency)}, timeout,
    )


def on_presence(dev_id, event, target, _rule, attributes):
    if int(event) != EVENT_INSERT or int(target) == TARGET_ALLOW:
        return
    attrs = {str(k): str(v).strip() for k, v in attributes.items() if v is not None}
    name = attrs.get("name") or "USB-устройство без имени"
    details = " · ".join(x for x in (attrs.get("id"), attrs.get("via-port")) if x)
    nid = show(
        "USB-устройство заблокировано",
        f"{name}\n{details}" if details else name,
        ["allow", "Разрешить", "allow-permanent", "Разрешить навсегда"],
        urgency=2, timeout=0,
    )
    pending[int(nid)] = (int(dev_id), attrs)


def quoted(value):
    if not value or not all(char.isprintable() for char in value):
        raise ValueError("USBGuard сообщил некорректный serial/hash")
    return '"' + value.replace("\\", "\\\\").replace('"', '\\"') + '"'


def rule_for(attrs):
    ident = attrs.get("id", "")
    if not re.fullmatch(r"[0-9a-fA-F]{4}:[0-9a-fA-F]{4}", ident):
        raise ValueError("USBGuard не сообщил корректный vendor:product ID")
    rule = f"allow id {ident.lower()}"
    if attrs.get("serial"):
        return f"{rule} serial {quoted(attrs['serial'])}"
    if attrs.get("hash"):
        return f"{rule} hash {quoted(attrs['hash'])}"
    if not ALLOW_BROAD:
        raise ValueError("Нет serial/hash; правило только по ID разрешит все устройства этой модели. Включи allowBroadRules только осознанно.")
    return rule


def remember(attrs):
    rule = rule_for(attrs)
    parent = os.path.dirname(RULES_FILE)
    if parent:
        os.makedirs(parent, exist_ok=True)
    name = " ".join(attrs.get("name", "").split()) or "без имени"
    fd = os.open(RULES_FILE, os.O_RDWR | os.O_CREAT | os.O_APPEND | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "a+", encoding="utf-8") as rules:
        if not stat.S_ISREG(os.fstat(rules.fileno()).st_mode):
            raise ValueError("USBGuard rules не является обычным файлом")
        os.fchmod(rules.fileno(), 0o600)
        rules.seek(0)
        if any(line.split("#")[0].strip() == rule for line in rules):
            return
        rules.write(f"{rule} # {name}\n")


def on_action(nid, action):
    action = str(action)
    if action not in ("allow", "allow-permanent"):
        return
    entry = pending.get(int(nid))
    if entry is None:
        return
    dev_id, attrs = entry
    if action == "allow-permanent":
        try:
            rule_for(attrs)
        except ValueError as error:
            show("USB-устройство не добавлено", str(error), urgency=2, timeout=0)
            return
    try:
        subprocess.run(["usbguard", "allow-device", str(dev_id)], check=True, capture_output=True, text=True)
    except (OSError, subprocess.CalledProcessError) as error:
        detail = getattr(error, "stderr", None) or str(error)
        show("USB-устройство не разрешено", detail.strip(), urgency=2, timeout=0)
        return
    if action == "allow-permanent":
        try:
            remember(attrs)
        except (OSError, ValueError) as error:
            show("Устройство разрешено временно", f"Не удалось сохранить правило: {error}", urgency=2, timeout=0)
            pending.pop(int(nid), None)
            return
        detail = "Навсегда — после следующего rebuild."
        if not attrs.get("serial") and not attrs.get("hash"):
            detail += " Правило по ID разрешает все экземпляры этой модели."
        show("Добавлено в белый список", detail, timeout=5000)
    pending.pop(int(nid), None)


def on_closed(nid, _reason):
    pending.pop(int(nid), None)


def main():
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    dbus.SystemBus().add_signal_receiver(
        on_presence,
        signal_name="DevicePresenceChanged",
        dbus_interface="org.usbguard.Devices1",
    )
    session = dbus.SessionBus()
    session.add_signal_receiver(
        on_action,
        signal_name="ActionInvoked",
        dbus_interface="org.freedesktop.Notifications",
        bus_name="org.freedesktop.Notifications",
    )
    session.add_signal_receiver(
        on_closed,
        signal_name="NotificationClosed",
        dbus_interface="org.freedesktop.Notifications",
        bus_name="org.freedesktop.Notifications",
    )
    GLib.MainLoop().run()


if __name__ == "__main__":
    main()
