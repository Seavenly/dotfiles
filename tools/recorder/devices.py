#!/usr/bin/env python3
"""The microphone a recording uses.

    devices.py mic         index, channels, rate and name of the mic

It prints one line of space-separated fields (the name last) and exits 1 when
there is no mic. The call is recorded by calltap, not through a device.
"""

import sys

# A loopback device carries the Mac's sound, not a voice. Older setups of this
# recorder installed BlackHole, and it may still be there.
LOOPBACK = "blackhole"


def inputs():
    import sounddevice as sd

    return [(index, device) for index, device in enumerate(sd.query_devices())
            if device["max_input_channels"] > 0]


def describe(index, device, channels=None):
    channels = channels or device["max_input_channels"]
    return f"{index} {channels} {int(device['default_samplerate'])} {device['name']}"


def find_mic():
    """The input the Mac is set to use, unless that is a loopback device.

    Meeting apps and webcams add inputs of their own, often silent, so the
    first one listed may not be the mic in use.
    """
    import sounddevice as sd

    available = dict(inputs())
    default = sd.default.device[0]
    if default in available and LOOPBACK not in available[default]["name"].lower():
        return describe(default, available[default], channels=1)
    for index, device in available.items():
        if LOOPBACK not in device["name"].lower():
            return describe(index, device, channels=1)
    return None


def main(argv=None):
    command = (sys.argv[1:] if argv is None else argv)[:1]
    if command != ["mic"]:
        sys.exit(__doc__)
    found = find_mic()
    if found is None:
        sys.exit(1)
    print(found)


if __name__ == "__main__":
    main()
