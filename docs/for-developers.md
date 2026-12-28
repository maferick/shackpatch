# For developers

How it works inside, how to build it, and the test commands. You do not need any of this to use ShackPatch.

## How it works

Sound travels as uncompressed 16-bit, 48 kHz mono over UDP, about 800 kbit/s per line and copy, so digital
modes are not touched by a lossy codec. The same port carries small control messages: each PC tells
the others twice a second its name and which lines it offers, with their names and colours. Both
travel encrypted, in one session per member of the station. [Security](security.md) has the details
and the layout of the messages.

Each input device is opened once, however many cords and lamps use it. The left and right halves of
a split input therefore stay in step at the source.

Every member has a session with every other member and sends to it directly. An input with cords to
three PCs makes three streams, each with its own thread and session, so a PC that disappears takes
nothing away from the others. Cords are kept with the id of the PC, not its name. A line that arrives is
never sent on.

The sound of one program comes from Windows' process loopback, asked for in 48 kHz stereo. It takes a process
and everything that one started, on whichever output they play. A program is kept by its name. Every second
ShackPatch looks which processes have it, and mixes the copies if there are several. Windows takes this sound
after the program's own slider in the volume mixer, but before the volume of the device. In the settings such
an input is stored as a recording device called "Sound from WSJT-X (one program)", because versions before 0.5
would call a file with an unknown kind of input damaged. They show it as unplugged and keep it.

Version 0.2 shows one other PC at a time and says in its messages whether that is you (`shows`). From 0.3
on it is always true, and the rest of the format is the same, so both can be in one station.

Every sound packet goes out twice, the second time 10 ms later as a datagram of its own (`twice`). Losses
on Wi-Fi come in bunches, so the copy must not follow right behind; and it must be in time for a
buffer of 40 ms, of which some 20 ms is left after the sound card and the packet itself took their part. The
second copy is marked, so that it does not count for the timing. A packet counts as lost when five later ones
have come without it. PCs with a version before 0.4 get one copy, because they would take the later arrival
for jitter.

The boards of the station (`shared`) are a list of names with the time of the last change, and the last
pick. Every hello carries all of it, and the latest of each wins, so there is no PC in charge and one that
was off catches up. Which cords are on a board is only in the settings of each PC.

Two sound cards never run at exactly the same speed. The receiver averages its buffer level over
several seconds and corrects the playback speed by a few millionths. That correction changes by at
most 5 ppm per second and never exceeds 300 ppm. If the buffer is far off, it skips or refills once
instead.

    src/core/   the engine; touches no sound card, socket or clock, so it can be tested in
                simulated time: packet, packetizer, seq, arrival, jitter, drift, resample, engine,
                wire (what a datagram is), secure (sessions between members), pairing (joining
                with a code), control (messages between members), link (the members and what
                each offers), shared (the boards of the station), twice (the second copy), release
                (what counts as a newer version)
    src/app/    board (what is wanted), station_boards (this PC's side of those),
                patching (makes it run), taps (one stream per input),
                program (the sound of one program),
                transmit (the safe and armed gate), cables (which devices are one
                virtual cable, who uses it, and which programs run), stalls (how late the audio threads run),
                secret (the station key in the settings), net, devices, input, config,
                update (looks for a newer version and installs it), http, firewall, autostart,
                tray (the icon by the clock) and tray_icon (what it looks like), single (one running
                copy per settings file), fault (what happens when a part fails), and the send and recv commands
    src/gui/    the window: panel (the board), rows (what is on it and what it says), details
                (the small panels), cables (what it says about them), station (pairing),
                about (also newer versions), settings, away (what the X does), theme,
                script
    tools/      release.ps1 builds the program to give away; analyse_wav.py checks a recorded tone;
                bad_network.py loses and delays packets; outsider.rs attacks two running copies;
                feed.rs is a pretend GitHub; notices.py lists other people's work

The audio threads run with raised priority, and the one that receives never waits for a lock that
the window or the housekeeping holds. The window draws itself only when something on it changes, at
most ten times a second and four behind other windows, because on a PC
without a graphics card drawing takes so much processor time that the sound suffers. `report` in a
test script prints frames per second, processor use and how late each audio thread ran.

The program goes on without its window. While that is minimized only `App::logic` runs, and while it is hidden
nothing is drawn, so nothing that matters may depend on `App::ui`. The icon by the clock has a thread of its own,
with a hidden window that also hears from Windows when the user logs off. ShackPatch then makes the
transmitters safe, saves and ends.

## Build

Needs Rust and the Visual Studio C++ build tools.

    cargo test
    cargo build --release

For a program to give away, use this instead. It leaves the names of your own folders out of the
program, checks that, puts it in `dist` and prints the SHA-256:

    powershell -File tools\release.ps1

(Cargo's own setting for this, `trim-paths`, is not in the stable version yet.)

Never build a release with nightly Rust: a known mistake in the encryption library (RUSTSEC-2026-0620) only
shows up there.

If linking fails with `LNK1104: cannot open file`, the folder path is too long for the Microsoft
linker (260 characters). Move the project or set `CARGO_TARGET_DIR` to a short path.

## Make a release

1. Put the new version in `Cargo.toml`, and run `cargo test`, which also updates `Cargo.lock`.
2. If a crate was added or updated, run `python tools/notices.py`. It writes
   `THIRD-PARTY-NOTICES.md` again, and stops at a licence that is not on its list. A test fails if you
   forget.
3. Commit, and push a tag with the same version: `git tag v0.6.2`, `git push origin v0.6.2`.
4. The workflow `release.yml` tests, builds, and makes a **draft** release. Download its
   `shackpatch.exe` and try it. Write what is new.
5. Publish the draft, **not** as a pre-release, and leave **Set as the latest release** on. From then
   on running copies find it. They ignore drafts and pre-releases.

A tag must look like `v0.6.2` and the program must be called `shackpatch.exe`, or updating does not
work. If you ever change the network format, raise the version in `wire.rs`, and keep the beacon as it
is, so that both sides can say who is older.

## Commands for testing

The same program has commands for a terminal:

    shackpatch devices
    shackpatch cables
    shackpatch recv --listen 127.0.0.1:47000 --sink "Speakers"
    shackpatch send --to 127.0.0.1:47000 --source tone:1000 --gain-db -30

`cables` shows which devices belong together as a cable, which programs have a device open, and whose sound
can be taken without a cable.

`send` and `recv` test the sound engine alone, without a station and so without protection. That is
why they only accept addresses on this PC.

`--source` is a device, `loopback:<playback device>`, `program:<name>` or `tone:<Hz>`. `--sink` is a device,
`wav:<file>` or `null`. See `shackpatch send --help` and `shackpatch recv --help`. The receiver prints
each second: packets received, lost, late, reordered and duplicated; how often the buffer ran dry;
its lowest/average/highest level; and the speed correction in ppm.

One test plays real sound and is skipped unless you ask for it. It needs VB-CABLE, and nobody listening to that
cable. It pairs two PCs inside one process, closes and restarts a program that plays, and records what
arrives:

    set SHACKPATCH_EXE=C:\path\to\shackpatch.exe
    cargo test --release real_program -- --ignored --nocapture

`built_in_browser_for_real` does the same for a cord from before 0.6.2 whose source was the built-in browser of
a program.

For the window: `--config <file>` uses another settings file, so two can run on one PC (give them
different ports). A second start with the same file shows the window of the first. `--in-tray` starts without the
window; **Start with Windows** uses it. `--listen-on 127.0.0.1` keeps it off the network whatever the settings say.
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

`"code": "123456"` in the same section makes **Add a PC** show that code instead of a random one, and
`code_lasts_s` sets how long it works. `"lose_percent": 3` loses that share of all outgoing datagrams at
random, and `twice_to_old` sends sound twice to versions before 0.4 as well. Like the rest of the section,
these are ignored without `--test`.

With stand-ins no real device is opened. `pretend_programs` are programs that have a device open (an empty name: the
program runs without sound; twice the same: it runs twice), `no_program_sound` acts like an old Windows,
`pretend_quiet` names those that have a device open but play nothing, and `"Web Radio>Helper"` is a helper that belongs to
Web Radio. `pretend_settings` says what Windows has a device set to, as `{ "rate": 48000, "bits": 24, "channels": 2 }`.
`pretend_default` is Windows' default output. `in_front` (true or false) sets how lively the lamps are. The buttons that open a web page or Windows' settings
only print what they would open. `record_to` saves what reaches each output. With `--test`,
`--script <file>` operates the window with simulated clicks; the steps are listed in
`src/gui/script.rs`. A step that fails ends the run with exit code 1 and a `.log` file next to the
script.

`"update_feed": "http://127.0.0.1:8123"` in the test section makes a pretend GitHub on this PC the
place to look for newer versions. Without it, a test run never asks. `cargo run --example feed` is such
a GitHub: the top of `tools/feed.rs` tells how to offer a good, a broken or a forged program. After an
update, the test goes on with the script `<name>.after.txt`.

`cargo test real_github -- --ignored` asks the real GitHub, to see that it still answers as expected.

`cargo run --example outsider` plays an attacker without the station key against running copies on this
PC, or a member that sends far too much. The top of `tools/outsider.rs` lists what it can do. `report` prints how many datagrams a copy
refused.

## Licences of what is built in

See [THIRD-PARTY-NOTICES.md](../THIRD-PARTY-NOTICES.md), made by `tools/notices.py`. The program
shows the same text.

---

[Back to the front page](../README.md)
