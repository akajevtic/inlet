import ctypes
import os
import statistics
import subprocess
import sys
import time
from ctypes import wintypes

user = ctypes.WinDLL("user32")
kernel = ctypes.WinDLL("kernel32")
user.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
user.FindWindowW.restype = wintypes.HWND
user.GetForegroundWindow.restype = wintypes.HWND
user.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
kernel.OpenProcess.restype = wintypes.HANDLE
kernel.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]
kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.c_void_p] * 4


class Memory(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (name, ctypes.c_size_t)
        for name in ("peak", "working", "a", "b", "c", "d", "pagefile", "peak_pagefile",
                     "private", "private_working", "shared_commit")
    ]


def memory(process):
    data = Memory(cb=ctypes.sizeof(Memory))
    if not kernel.K32GetProcessMemoryInfo(process, ctypes.byref(data), data.cb):
        raise ctypes.WinError()
    return data.private_working / 2**20, data.private / 2**20


def cpu(process):
    times = [ctypes.c_ulonglong() for _ in range(4)]
    kernel.GetProcessTimes(process, *[ctypes.byref(item) for item in times])
    return (times[2].value + times[3].value) / 1e7


def size(window):
    area = wintypes.RECT()
    user.GetWindowRect(window, ctypes.byref(area))
    return area.right - area.left, area.bottom - area.top


def load(process, seconds):
    before, start = cpu(process), time.perf_counter()
    time.sleep(seconds)
    return 100 * (cpu(process) - before) / (time.perf_counter() - start) / os.cpu_count()


def shot(name):
    script = (
        "Add-Type -AssemblyName System.Drawing;"
        "$b=New-Object Drawing.Bitmap 700,210;"
        "$g=[Drawing.Graphics]::FromImage($b);"
        f"$g.CopyFromScreen({center - 350},0,0,0,$b.Size);"
        f"$b.Save('{name}')"
    )
    subprocess.run(["powershell", "-NoProfile", "-Command", script], check=True)


program, shots = os.path.abspath(sys.argv[1]), sys.argv[2] if len(sys.argv) > 2 else None
center = user.GetSystemMetrics(0) // 2
home = wintypes.POINT()
user.GetCursorPos(ctypes.byref(home))
away = (center, 600)
app = subprocess.Popen([program])
try:
    user.SetCursorPos(*away)
    time.sleep(3)
    window = user.FindWindowW("InletNotch", None)
    process = kernel.OpenProcess(0x1000 | 0x0400 | 0x0010, False, app.pid)
    front = user.GetForegroundWindow()
    closed = size(window)
    print(f"collapsed: size {closed}, memory {memory(process)[0]:.1f} MB "
          f"(committed {memory(process)[1]:.1f}), cpu {load(process, 6):.2f}%")
    if shots:
        shot(os.path.join(shots, "collapsed.png"))

    delays, kept = [], True
    for turn in range(8):
        user.SetCursorPos(center, 12)
        start = time.perf_counter()
        while size(window) == closed and time.perf_counter() - start < 2:
            pass
        delays.append((time.perf_counter() - start) * 1000)
        time.sleep(0.7)
        if turn == 0:
            full = size(window)
            user.SetCursorPos(center - 110, 150)
            time.sleep(0.1)
            user.mouse_event(2, 0, 0, 0, 0)
            user.mouse_event(4, 0, 0, 0, 0)
            time.sleep(0.2)
            print(f"expanded: size {full}, memory {memory(process)[0]:.1f} MB "
                  f"(committed {memory(process)[1]:.1f}), cpu {load(process, 4):.2f}%")
            if shots:
                shot(os.path.join(shots, "expanded.png"))
        kept &= user.GetForegroundWindow() == front
        user.SetCursorPos(*away)
        time.sleep(1.1)
        kept &= user.GetForegroundWindow() == front
    print(f"delay: median {statistics.median(delays):.0f} ms, worst {max(delays):.0f} ms")
    print(f"focus kept: {kept}")
    print(f"collapsed again: size {size(window)}, memory {memory(process)[0]:.1f} MB")
finally:
    app.kill()
    user.SetCursorPos(home.x, home.y)
