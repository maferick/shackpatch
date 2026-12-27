# Getting started

From PCs with nothing set up to sound going across. It starts with two; more is the same again.

## Set it up

1. Download `shackpatch.exe` from the [Releases page](https://github.com/maferick/shackpatch/releases) and copy it to each PC, for example into `Documents\shackpatch`.
   There is nothing to install. Use the same version on all of them.
2. Double-click it on each PC. Windows may warn that it does not know the program, or ask whether
   ShackPatch may use the network: allow it on **private** networks. If a bar in the window says
   that Windows Firewall is keeping other PCs out, click **Allow ShackPatch on this network** and
   agree to the Windows question. Do this on each PC.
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

To send the radio's sound to another PC: on the radio PC, plug the radio's input into **Send to
(other PC)**. It appears on the other PC on the left of the strip, with the same name and colour.
Plug it into the output your program listens to. Plug in another input there for a second signal.

![The PC that shows a code](images/pairing-code.png)

![The first start: every device has a Pin button](images/first-start.png)

## More than two PCs

A station can have six PCs. To add one, click **Add a PC** in Settings and type the code on the new PC.
It links with all the others by itself, and you do not have to go past them.

![A board with three other PCs](images/board-four-pcs.png)

- Every other PC gets its own part at the top: what arrives from it on the left, **Send to** it on the
  right. **Click the name** to fold its lines away. The cords stay in.
- **One input can go to several PCs.** Drag a cord to each.
- **A line that arrives cannot be sent on** to another PC. Plug it in on the PC it comes from: that PC
  reaches all others too. So there are no loops and no added delay.
- A PC that is off turns grey. Its cords wait, and the sound between the others goes on.

## Using the board

- **The lamps** at a jack show that sound is there, and how loud.
- **Click a cord** to see how it is doing, or to pull it. **Unplug everything** is at the bottom.
  Both can be undone for ten seconds.
- **A dashed cord** passes no sound now. The tag on it says why: *waiting* for another PC,
  *unplugged* device, or a *safe* transmitter. It continues by itself, except into a transmitter.
  A *choppy* cord loses some of the sound.
- **Click a row** for its name, loudness, left or right channel, and the colour of its cords.
- **Split into left and right**, in the same panel, makes two rows of one input, each with its own
  jack. For a radio that puts a different receiver on each side. Splitting and joining pull the
  cords of that input; Undo brings them back.
- **Computer sound and test tone** folds out on the left: a quiet test tone, and the sound that is
  already playing on each output.
- One input can go to several outputs and PCs, and several inputs can go to one output.

**Boards** are sets of cords, for example one for FT8 and one for SSB. Switch at the top right.
**Save as new** starts a board with the cords that are in now. Names, pins, loudness and the
transmitter mark are the same on all boards.

![One radio input split into left and right, each sent as its own line](images/split-left-right.png)

## One click for all PCs

A board can be for one PC, or **for the whole station**. A station board is a name that every PC knows,
such as "Contest". Each PC has its own cords on it. Pick it on any PC, and all PCs switch.

![The menu with the two kinds of boards](images/boards-menu.png)

1. On any PC, click **Board**, then **Save as new**. Type a name, tick **For the whole station**, and click
   **Save**. For a board you have already, tick **Use ... for the whole station** in the same menu.
2. All PCs are on the new board now. It starts with the cords each PC had in, so the sound goes on.
   If a PC has a board with that name already, it uses that one.
3. Go to each PC and arrange its cords. They are kept on that PC only.

Good to know:

- **It does not matter which PC you use.** The last pick counts. A PC that was off follows when it is
  back.
- **Rename** and **Delete** do the same on every PC. **Undo** brings a deleted board back, with the
  cords of every PC.
- Taking the tick off again leaves every PC its cords, as a board of its own.
- **One PC can do something else.** Pick one of its own boards. A line at the top then says which
  board the station uses, with a button to go back. It also goes back when somebody picks a
  station board.
- **The transmitter becomes safe** when the board changes, also from another PC. Arming is always done
  by hand, on the PC with the radio.

![This PC is on a board of its own](images/own-board.png)

## New versions

When a line says that a new version is out, click **Update**, and do the same on the other PCs. See
[New versions](settings-and-problems.md#new-versions).

## What is remembered

Everything except "armed" is remembered in `shackpatch.json` next to the program. If you used an
earlier version, your cords, names, pins and boards move over, and the old file is kept next to it, as
`shackpatch.before-0.4.json` (`before-0.3` or `before-boards` if it is from an older version).

Coming from 0.1, you have to pair the PCs once.

---

[Back to the front page](../README.md)
