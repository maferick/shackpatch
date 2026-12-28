# ShackPatch

[![Build](https://github.com/maferick/shackpatch/actions/workflows/build.yml/badge.svg)](https://github.com/maferick/shackpatch/actions/workflows/build.yml)
[![Download](docs/images/badge-download.svg)](https://github.com/maferick/shackpatch/releases/latest)
[![Windows 11](docs/images/badge-windows.svg)](#what-you-need)
[![Licence: MIT](docs/images/badge-licence.svg)](LICENSE)

**A sound switchboard for a radio shack with two or more Windows PCs.**

You plug a cord from an input to an output, like on an old telephone switchboard. Your other PCs are
outputs too. What you plug in there shows up on that PC as a new input, ready to be plugged in again.

![The board on the PC with the radio: three cords, one of them to the other PC](docs/images/board-radio-pc.png)

With more PCs, each has its own part at the top:

![The same board with three other PCs](docs/images/board-four-pcs.png)

## What it is for

Your radio hangs on one PC. The program you want to use runs on another. ShackPatch carries the
sound between them over your home network.

- **Send the radio's sound to another PC**, and send that PC's sound back to the transmitter.
- **Use up to six PCs together.** One input can go to several of them at the same time.
- **Send several signals at once.** Left and right of one radio can travel as two separate lines.
- **Keep the transmitter quiet until you say so.** The output to the radio stays silent until you
  arm it.
- **Save a board per activity**, for example one for FT8 and one for voice. Make it a board for the
  whole station, and one click on any PC puts all of them in the right setup.
- **Take the sound of one program**, such as WSJT-X, without a virtual cable and without the pings of Windows.
- **See what your virtual cables are doing**, and which name to pick in the other program.
- **Close the window and it keeps running**, as an icon by the clock. The icon turns into a red TX while the
  transmitter is armed.
- **Hear about new versions**, and update with one click. You can turn that off.

The same small program runs on every PC. There is nothing to install.

## What you need

- Two to six PCs with Windows 11, on the same home network. A network cable works better than Wi-Fi.
- One **virtual cable**, but only if a program like WSJT-X has to hear the sound. The first VB-CABLE is
  free. For the sound a program makes you need none. Set both sides of the cable to the same setting in Windows;
  the WSJT-X guide recommends 48000 Hz. [Programs and virtual cables](docs/virtual-cables.md) explains it.

## Start here

**[Your first setup, step by step](docs/first-setup.md)** takes one station from nothing to FT8 on the air, with a
picture for each step. In short:

1. Download `shackpatch.exe` from the [Releases page](https://github.com/maferick/shackpatch/releases), put it in a
   folder of its own on each PC, such as `Documents\ShackPatch`, and double-click it.
2. Windows may say it does not know the program: choose **More info**, then **Run anyway**. It
   also asks whether the program may use the network. Allow it on **private** networks, on each PC.
3. Click **Start a station** on one PC and then **Add a PC**. Type the code it shows on the other PC.
4. **Pin** the inputs and outputs you use, and drag a cord from the round jack of an input to the jack of
   an output.

## Where it stands

This is an early version. Read this before you connect a transmitter.

- **Tried at one real station so far.** Two PCs, with the sound of a receiver going from one into WSJT-X on
  the other. Sending to a transmitter through ShackPatch and long sessions still have to be tried.
- **Tested on Windows 11 only.**
- **Only PCs you paired can link**, and everything between them is encrypted. That part has not been
  checked by a security professional. [Security](docs/security.md) says what it does and does not
  protect.
- **Updating from within the program is new.** The program has no separate signature:
  [Security](docs/security.md#updates) explains what that means.
- **The transmit switch only holds back sound from ShackPatch.** It does not key your radio or stop
  it from being keyed, and other programs can still play to the same output.
  See [The transmitter switch](docs/transmitter.md).
- **The sound is not compressed**: 16-bit, 48 kHz, one channel per line. Everything is sent twice, so
  that sound lost on the way is filled in. That takes about 1.6 megabit per second per line, or half of
  it if you turn that off. A line to three PCs counts three times.

## More to read

- [Your first setup, step by step](docs/first-setup.md)
- [Using the board](docs/getting-started.md): cords, more PCs, and boards for the whole station
- [Programs and virtual cables](docs/virtual-cables.md)
- [The transmitter switch](docs/transmitter.md)
- [Settings, and what to do when something does not work](docs/settings-and-problems.md)
- [Security](docs/security.md)
- [For developers](docs/for-developers.md): how it works, how to build it

## Licence

[MIT](LICENSE). ShackPatch is built with the work of many others, listed with their licences in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) and in the program, under Settings, About.

ShackPatch is for [PA0BWL](https://pa0bwl.com), on the air since 1971. From his son, PA0BWL junior.
