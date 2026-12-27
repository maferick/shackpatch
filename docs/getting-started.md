# Getting started

From two PCs with nothing set up to sound going across.

## Set it up

1. Download `shackpatch.exe` from the [Releases page](https://github.com/maferick/shackpatch/releases) and copy it to both PCs, for example into `Documents\shackpatch`.
   There is nothing to install. Use the same version on both: 0.2 cannot talk to 0.1.
2. Double-click it on both PCs. Windows may warn that it does not know the program, or ask whether
   ShackPatch may use the network: allow it on **private** networks. If a bar in the window says
   that Windows Firewall is keeping the other PC out, click **Allow ShackPatch on this network** and
   agree to the Windows question. Do this on both PCs.
3. Pair the PCs. You do this once:
   - On one PC, click **Start a station** and give it a name, your call sign for example.
   - Click **Add a PC** there. It shows a code of six digits.
   - The other PC notices and asks for the code. Type it and click **Join**.

   From then on they link by themselves, and no other PC on the network can get in.
4. The first time, every input and output is listed. **Pin** the ones you use, and click a row to
   give it your own name. **Show sound levels** makes the lamps move, to find out which input is
   which. Then click **Done**: the rest folds away under "more inputs" and "more outputs".
5. On the PC with the transmitter, click the output that goes to the radio and tick
   **This goes to the transmitter**.
6. Drag from the round jack of an input to the jack of an output. Clicking both works too.

To send the radio's sound to the other PC: on the radio PC, plug the radio's input into **Send to
(other PC)**. It appears on the other PC on the left of the strip, with the same name and colour.
Plug it into the output your program listens to. Do it again with **Send another** for a second
signal.

![The PC that shows a code](images/pairing-code.png)

![The first start: every device has a Pin button](images/first-start.png)

## Using the board

- **The lamps** at a jack show that sound is there, and how loud.
- **Click a cord** to see how it is doing, or to pull it. **Unplug everything** is at the bottom.
  Both can be undone for ten seconds.
- **A dashed cord** passes no sound now. The tag on it says why: *waiting* for the other PC,
  *unplugged* device, or a *safe* transmitter. It continues by itself, except into a transmitter.
  A *choppy* cord loses some of the sound.
- **Click a row** for its name, loudness, left or right channel, and the colour of its cords.
- **Split into left and right**, in the same panel, makes two rows of one input, each with its own
  jack. For a radio that puts a different receiver on each side. Splitting and joining pull the
  cords of that input; Undo brings them back.
- **Computer sound and test tone** folds out on the left: a quiet test tone, and the sound that is
  already playing on each output.
- One input can go to several outputs, and several inputs can go to one.

**Boards** are sets of cords, for example one for FT8 and one for SSB. Switch at the top right.
**Save as new** starts a board with the cords that are in now. Each PC has its own boards. Names,
pins, loudness and the transmitter mark are the same on all boards.

![One radio input split into left and right, each sent as its own line](images/split-left-right.png)

## New versions

When a line says that a new version is out, click **Update**, and do the same on the other PC. See
[New versions](settings-and-problems.md#new-versions).

## What is remembered

Everything except "armed" is remembered in `shackpatch.json` next to the program. If you used an
earlier version, your cords become the board "Default", and the old file is kept as
`shackpatch.before-boards.json`.

Coming from 0.1, you have to pair the PCs once. Your boards, names and pins stay.

---

[Back to the front page](../README.md)
