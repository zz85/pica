"""Makes the screen of GitHub's Windows large enough for Pica: it starts with 1024x768."""
import ctypes
from ctypes import wintypes


class Mode(ctypes.Structure):
    """DEVMODEW, as it is for displays."""

    _fields_ = [
        ("device", wintypes.WCHAR * 32),
        ("versions", wintypes.WORD * 2),
        ("size", wintypes.WORD),
        ("extra", wintypes.WORD),
        ("fields", wintypes.DWORD),
        ("position", wintypes.LONG * 2),
        ("turned", wintypes.DWORD * 2),
        ("rest", ctypes.c_short * 5),
        ("form", wintypes.WCHAR * 32),
        ("dots", wintypes.WORD),
        ("bits", wintypes.DWORD),
        ("width", wintypes.DWORD),
        ("height", wintypes.DWORD),
        ("flags", wintypes.DWORD),
        ("frequency", wintypes.DWORD),
        ("more", wintypes.DWORD * 8),
    ]


user = ctypes.windll.user32
modes, number, mode = set(), 0, Mode()
mode.size = ctypes.sizeof(Mode)
while user.EnumDisplaySettingsW(None, number, ctypes.byref(mode)):
    modes.add((mode.width, mode.height))
    number += 1
width, height = (1920, 1080) if (1920, 1080) in modes else max(modes)
mode.width, mode.height, mode.fields = width, height, 0x80000 | 0x100000
answer = user.ChangeDisplaySettingsW(ctypes.byref(mode), 0)
now = user.GetSystemMetrics(0), user.GetSystemMetrics(1)
print(f"::notice title=screen::{width}x{height}: {answer}, now {now[0]}x{now[1]}")
