# For developers

How it works inside, how to build it, and the test commands. You do not need any of this to use ShackPatch.

## How it works

Sound travels as uncompressed 16-bit, 48 kHz mono over UDP, about 800 kbit/s per line, so digital
modes are not touched by a lossy codec. The same port carries small control messages: each PC tells
the other twice a second its name and which lines it offers, with their names and colours.

Each input device is opened once, however many cords and lamps use it. The left and right halves of
a split input therefore stay in step at the source.

Two sound cards never run at exactly the same speed. The receiver averages its buffer level over
several seconds and corrects the playback speed by a few millionths. That correction changes by at
most 5 ppm per second and never exceeds 300 ppm. If the buffer is far off, it skips or refills once
instead.

    src/core/   the engine; touches no sound card, socket or clock, so it can be tested in
                simulated time: packet, packetizer, seq, arrival, jitter, drift, resample, engine,
                control (messages between PCs), link (finding and following the other PC)
    src/app/    board (what is wanted), patching (makes it run), station (one stream per input),
                transmit (the safe and armed gate), cables (which devices are one
                virtual cable, and who uses it), stalls (how late the audio threads run), net, devices, input, config,
                firewall, autostart, and the send and recv commands
    src/gui/    the window: panel (the board), rows (what is on it and what it says), details
                (the small panels), cables (what it says about them), settings, theme, script
    tools/      analyse_wav.py checks a recorded tone; bad_network.py loses and delays packets

The audio threads run with raised priority, and the one that receives never waits for a lock that
the window or the housekeeping holds. The window draws itself only when something on it changes, at
most ten times a second and four behind other windows, because on a PC
without a graphics card drawing takes so much processor time that the sound suffers. `report` in a
test script prints frames per second, processor use and how late each audio thread ran.

## Build

Needs Rust and the Visual Studio C++ build tools.

    cargo build --release
    cargo test

If linking fails with `LNK1104: cannot open file`, the folder path is too long for the Microsoft
linker (260 characters). Move the project or set `CARGO_TARGET_DIR` to a short path.

## Commands for testing

The same program has commands for a terminal:

    shackpatch devices
    shackpatch cables
    shackpatch recv --listen 0.0.0.0:47000 --sink "Speakers"
    shackpatch send --to 192.168.1.20:47000 --source tone:1000 --gain-db -30

`cables` shows which devices belong together as a cable, and which programs have a device open.

`--source` is a device, `loopback:<playback device>` or `tone:<Hz>`. `--sink` is a device,
`wav:<file>` or `null`. See `shackpatch send --help` and `shackpatch recv --help`. The receiver prints
each second: packets received, lost, late, reordered and duplicated; how often the buffer ran dry;
its lowest/average/highest level; and the speed correction in ppm.

For the window: `--config <file>` uses another settings file, so two can run on one PC (give them
different ports). `--listen-on 127.0.0.1` keeps it off the network whatever the settings say.
`--screenshot <png>` with `--screenshot-after-s <seconds>` and `--exit-after-screenshot` saves a
picture.

`--test` is for test runs: it stays on 127.0.0.1, never opens a message box, and is the only way to
get stand-in devices. Those come from a `test` section in the settings file:

    "test": {
      "pretend_inputs": [{ "name": "Line (Radio)", "level_db": -24, "hz": 700, "right_hz": 1900 }],
      "pretend_outputs": ["Speakers (Radio)"],
      "pretend_programs": [["WSJT-X", "CABLE Output (VB-Audio Virtual Cable)"]],
      "pretend_default": "Speakers (Radio)",
      "record_to": "C:/some/folder"
    }

With stand-ins no real device is opened. `pretend_programs` are programs that have a device open,
`pretend_default` is Windows' default output. `in_front` (true or false) sets how lively the lamps are. The buttons that open a web page or Windows' settings
only print what they would open. `record_to` saves what reaches each output. With `--test`,
`--script <file>` operates the window with simulated clicks; the steps are listed in
`src/gui/script.rs`. A step that fails ends the run with exit code 1 and a `.log` file next to the
script.

## Licences of what is built in

The typeface is Barlow Semi Condensed (SIL Open Font License, `assets/fonts/OFL.txt`). The icons are
Phosphor (MIT), through the `egui-phosphor` crate.

---

[Back to the front page](../README.md)
