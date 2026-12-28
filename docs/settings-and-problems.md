# Settings, and what to do when something does not work

What each setting means, and the problems people run into most.

## Settings

| Setting               | Meaning                                                              |
|-----------------------|----------------------------------------------------------------------|
| This PC               | The name the other PCs see. Normally the Windows computer name       |
| Look                  | Light, dark, or whatever Windows uses                                |
| Station               | The PCs that belong together. See below                              |
| Sound to the other PCs | Whether everything is sent twice. See below                          |
| Cables on this PC     | The virtual cables, what each is used for, and whether you need one  |
| Windows Firewall      | Whether other PCs can get in, with a button to allow it              |
| Starting up           | **Start with Windows**, off unless you turn it on. What closing the window does. See below |
| New versions          | Whether to look for one every day. See below                         |
| Advanced: Buffer      | Sound held in reserve, 40 ms normally. Raise it if sound drops out   |
| Advanced: Port        | 47000 normally                                                       |
| Advanced: Address     | For when a PC is not found by itself                                 |
| About                 | The version, the project page, and whose work is in the program      |

![Settings, with the list of cables on this PC](images/settings-cables.png)

## The station

- **Add a PC** shows a code. Type it on the new PC within two minutes. After three wrong tries you
  need a new code.
- **New station key** shuts out every other PC. Use it to remove a PC, or when one is lost. Then add
  the PCs that stay again.
- **Leave this station** makes this PC forget the station. It needs a new code to come back.
- A station can have **six PCs**, those that are off included. For a seventh, take one out first:
  **Leave this station** on that PC, or **Forget** it if it is gone.
- **Forget** takes a PC that is gone for good off the list of this PC. It does not lock it out: that
  takes a new station key.
- After a **new station key**, the other PCs show who made it, and ask for a code. Until then they still
  link with each other.

[Security](security.md) tells what this protects.

- A PC that **leaves** keeps its cords. The boards of the station become boards of its own.

[Station boards](getting-started.md#one-click-for-all-pcs) explains how one click switches all PCs.

## Closing the window

The X closes the window, not ShackPatch. The sound goes on, and ShackPatch is an icon by the clock. **Click the
icon** to open the window again. **Right-click it** and choose **Quit ShackPatch** to stop. That makes the
transmitter safe first.

| Icon | It means |
|------|----------|
| ![A brass ring with a blue plug](images/icon-linked.png) | Linked. Point at the icon to see to which PCs |
| ![A yellow triangle](images/icon-look.png) | Look: a PC you need is not there, or the transmitter went safe by itself |
| ![A red square with TX](images/icon-armed.png) | **The transmitter is armed.** Right-click to make it safe |
| ![An empty ring](images/icon-alone.png) | Not in a station, or no other PC in it yet |

- **No icon?** Windows hides new icons. Click the small arrow **^** next to the clock, and drag the icon from
  there to the taskbar. Do this on the PC with the radio, so that you always see the red TX.
- **Cannot find the window?** Start ShackPatch again. That brings up the one that is running.
- With no station and no cords there is nothing to keep running, and the X stops ShackPatch.
- If you want the X to stop it always, turn off **Keep running when the window is closed**.
- **Start with Windows** starts ShackPatch as the icon, without the window. The cords work right away, and the
  transmitter is safe.

## Send everything twice

Sound travels in small packets, and on a poor network some of them do not arrive. Each one is
therefore sent a second time, a hundredth of a second later. If the first is lost, the second fills
the gap, without extra delay.

- **It helps on Wi-Fi** and other networks that lose a packet now and then. If both copies are lost,
  because the network was gone for longer, you still hear a gap.
- **It does not help a PC that is too busy.**
- It takes about 1.6 megabit per second per line instead of 0.8. Turn it off if that is too much.
- Each PC decides for the lines that it sends. A PC with a version before 0.4 gets everything once.

To see whether you need it, click a cord that comes from another PC, on the PC where it arrives, and open
**The numbers**. *Saved by the second copy* counts the gaps you did not hear, *Lost on the way* those you
did.

![The numbers of a cord on a poor network](images/numbers.png)

## New versions

![The line that says a new version is out](images/new-version.png)

- Once a day ShackPatch asks GitHub whether there is a newer version. It sends nothing about you or
  your PC. Turn it off in Settings if you do not want that. **Look now** always works.
- If there is one, a line says so. **See what is new** opens the page about it. Nothing is downloaded
  until you click **Update**.
- **Update** gets the new version, checks it, and starts it. That takes a few seconds, in which there
  is no sound. Your settings, station and cords stay.
- Set the transmitter to safe first. ShackPatch does not update while it is armed.
- **Update the other PCs too.** Settings shows which PC runs another version.
- **You can do one PC at a time.** Until a PC has 0.4 it does not follow the boards of the station, and the
  others say **"Update ..."** with its name. Its sound goes on as before.
- **A PC with 0.2** links to only one other PC. To choose which one until you update it, use **Put on the
  board** in its settings.
- **PCs with 0.6.0 and 0.6.2 work together.** What a device is set to on the other PC only shows when both
  have 0.6.2.
- If the new version does not start, the old one comes back by itself.
- **Going back from 0.4 to 0.3** keeps all your cords and boards. Only which boards were the station's is
  forgotten.

ShackPatch can only replace itself in a folder where you may write, such as `Documents\ShackPatch`. If it says that
it cannot, download the new `shackpatch.exe` yourself and put it over the old one.

## If something does not work

- **A PC is not found.** Both PCs must be on the same network with ShackPatch running. Check
  the firewall line in Settings on both. Otherwise fill in that PC's address under Advanced.
- **"... cannot hear this PC"**: the firewall on that other PC is in the way.
- **"... is on, but not in this station"**: it left, or one of the two has a new station key. Add it
  again with a code. If you did neither, the firewall on that PC may be in the way.
- **"... runs an older ShackPatch"** or a **newer** one: put the same version on all PCs.
- **"Update ...: 0.2.0 links to one PC at a time"**: click Update on that PC.
- **"Update ...: 0.3.0 does not follow station boards"**: click Update on that PC.
- **"The station uses the board ..."**: this PC is on another one. Click the button to go back, or leave it.
- **"Another PC just changed the board"**: you clicked **Transmit** right after that. Look at the cords
  first, then click again.
- **"This line comes from ... To send it to ..., plug it in on ..."**: lines are not passed on. Go to the
  PC that is named, and send it to the third PC from there.
- **"A station can have 6 PCs"**: see [The station](#the-station).
- **"That code is no longer valid"**: another PC used it, or it was stopped. Click **Add a PC** again.
- **The new PC does not ask for the code**: click **Join with a code** there. If the strip still does
  not name the PC that shows the code, it cannot be found. See the first point.
- **"The station key in these settings only works for ..."**: the settings came from another PC or
  Windows user. Pair this PC again.
- **"Waiting for WSJT-X"**: the program is closed. The cord works again when you start it.
- **"Muted in the Windows volume mixer"**: nothing of that program arrives here either. Open the Windows volume
  mixer and set its slider to 100.
- **"Plays to ... by itself too"**: the program sends its sound straight to the transmitter, past the switch.
  [Pick another output](virtual-cables.md#the-program-talks-no-cable) in the program.
- **Sound drops out** on Wi-Fi: check that the PC that sends it has **Send everything twice** on. Then raise
  the buffer, or use a network cable. If it happens when the PC is
  very busy, close other programs.
- **"Sound dropped once"** is a click. **"Sound kept dropping for 3 minutes"** is a long bad stretch, so look for the
  cause.
- **Nothing comes out of a virtual cable, and it says "Transmit, safe"**: it is marked as a transmitter. If the
  program that listens to it does not key your transmitter, pull its cord, click its row, and untick **This goes to
  the transmitter**.
- **"... is safe again: ... has gone"**: that PC was silent for ten seconds, or was closed, and had a cord to
  the transmitter. Arm it again when you are ready. After sleep of this PC the transmitter is safe too.
- **"... just became safe by itself"**: that happened right before your click on **Transmit**. Look why, and
  click again.
- **"Your settings cannot be read"**: another program, such as a virus scanner or a backup, had the file open.
  ShackPatch left the file alone and saves nothing now. Quit it and start it again, and your settings are back.
- **"The settings file was damaged"**: ShackPatch started afresh and kept the old file next to it, with
  *damaged* in its name.
- **"Something went wrong in ShackPatch, so it started itself again"**: that is a mistake in the program. The
  transmitter is safe and your cords are back. Please
  [report it](https://github.com/maferick/shackpatch/issues) with the few words at the end of the line. If it
  happens three times in a row, ShackPatch stops and says so.
- **The window does not open**: start it with `shackpatch --opengl`.

---

[Back to the front page](../README.md)
