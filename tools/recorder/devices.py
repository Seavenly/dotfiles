#!/usr/bin/env python3
"""The audio devices a recording uses, and whether the call can be heard.

    devices.py blackhole   index, channels and rate of BlackHole 2ch
    devices.py mic         index, channels, rate and name of the mic
    devices.py call        whether the Mac's sound output reaches BlackHole

The first two print one line of space-separated fields (the name last) and
exit 1 when there is no such device. `call` exits 0 when the output reaches
BlackHole, 1 when it doesn't (printing the output's name, then the name of
an output that would, if there is one), and 2 when it can't tell.
"""

import sys

BLACKHOLE = "blackhole"


def inputs():
    import sounddevice as sd

    return [(index, device) for index, device in enumerate(sd.query_devices())
            if device["max_input_channels"] > 0]


def describe(index, device, channels=None):
    channels = channels or device["max_input_channels"]
    return f"{index} {channels} {int(device['default_samplerate'])} {device['name']}"


def find_blackhole():
    for index, device in inputs():
        if "blackhole 2ch" in device["name"].lower():
            return describe(index, device)
    return None


def find_mic():
    """The input the Mac is set to use, unless that is BlackHole.

    Meeting apps and webcams add inputs of their own, often silent, so the
    first one listed may not be the mic in use.
    """
    import sounddevice as sd

    available = dict(inputs())
    default = sd.default.device[0]
    if default in available and BLACKHOLE not in available[default]["name"].lower():
        return describe(default, available[default], channels=1)
    for index, device in available.items():
        if BLACKHOLE not in device["name"].lower():
            return describe(index, device, channels=1)
    return None


class CoreAudio:
    """Just enough of Core Audio to follow the default output to its devices."""

    def __init__(self):
        import ctypes
        import ctypes.util

        self.ctypes = ctypes
        self.audio = ctypes.CDLL(ctypes.util.find_library("CoreAudio"))
        self.cf = ctypes.CDLL(ctypes.util.find_library("CoreFoundation"))
        self.cf.CFStringGetCString.argtypes = [
            ctypes.c_void_p, ctypes.c_char_p, ctypes.c_long, ctypes.c_uint32]
        self.cf.CFRelease.argtypes = [ctypes.c_void_p]

        class Address(ctypes.Structure):
            _fields_ = [("selector", ctypes.c_uint32), ("scope", ctypes.c_uint32),
                        ("element", ctypes.c_uint32)]

        self.Address = Address
        for name in ("AudioObjectGetPropertyData", "AudioObjectGetPropertyDataSize"):
            getattr(self.audio, name).restype = ctypes.c_int32

    @staticmethod
    def code(text):
        return int.from_bytes(text.encode(), "big")

    def address(self, selector):
        return self.Address(self.code(selector), self.code("glob"), 0)

    def ids(self, device, selector):
        ctypes = self.ctypes
        address = self.address(selector)
        size = ctypes.c_uint32(0)
        if self.audio.AudioObjectGetPropertyDataSize(
                device, ctypes.byref(address), 0, None, ctypes.byref(size)):
            return []
        values = (ctypes.c_uint32 * (size.value // 4))()
        if self.audio.AudioObjectGetPropertyData(
                device, ctypes.byref(address), 0, None, ctypes.byref(size), values):
            return []
        return list(values)

    def name(self, device):
        ctypes = self.ctypes
        address = self.address("lnam")
        text = ctypes.c_void_p()
        size = ctypes.c_uint32(ctypes.sizeof(text))
        if self.audio.AudioObjectGetPropertyData(
                device, ctypes.byref(address), 0, None, ctypes.byref(size), ctypes.byref(text)):
            return ""
        buffer = ctypes.create_string_buffer(512)
        self.cf.CFStringGetCString(text, buffer, len(buffer), 0x08000100)  # UTF-8
        self.cf.CFRelease(text)
        return buffer.value.decode()

    def default_output(self):
        found = self.ids(1, "dOut")  # the system object's default output
        return found[0] if found else None

    def reaches(self, device, word, depth=0):
        """Whether `device`, or a device it combines, has `word` in its name."""
        if word in self.name(device).lower():
            return True
        return depth < 3 and any(self.reaches(sub, word, depth + 1)
                                 for sub in self.ids(device, "agrp"))

    def outputs(self):
        return [device for device in self.ids(1, "dev#") if self.ids(device, "agrp")]


def check_call():
    if sys.platform != "darwin":
        return 2, []
    try:
        audio = CoreAudio()
        output = audio.default_output()
        if output is None:
            return 2, []
        if audio.reaches(output, BLACKHOLE):
            return 0, []
        better = [audio.name(device) for device in audio.outputs()
                  if audio.reaches(device, BLACKHOLE)]
        return 1, [audio.name(output), *better[:1]]
    except OSError:
        return 2, []


def main(argv=None):
    command = (sys.argv[1:] if argv is None else argv)[:1]
    if command == ["blackhole"]:
        found = find_blackhole()
    elif command == ["mic"]:
        found = find_mic()
    elif command == ["call"]:
        status, lines = check_call()
        for line in lines:
            print(line)
        sys.exit(status)
    else:
        sys.exit(__doc__)
    if found is None:
        sys.exit(1)
    print(found)


if __name__ == "__main__":
    main()
