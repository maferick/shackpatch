# Settings, and what to do when something does not work

What each setting means, and the problems people run into most.

## Settings

| Setting               | Meaning                                                              |
|-----------------------|----------------------------------------------------------------------|
| This PC               | The name the other PCs see. Normally the Windows computer name       |
| Look                  | Light, dark, or whatever Windows uses                                |
| Station               | The PCs that belong together. See below                              |
| Cables on this PC     | The virtual cables, and what each is used for                        |
| Windows Firewall      | Whether other PCs can get in, with a button to allow it              |
| Start with Windows    | Off unless you turn it on                                            |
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
- **From 0.2 to 0.3** you can do one PC at a time. A PC with 0.2 links to one other PC at a time. The
  others say **"Update ..."** with its name. To choose which one it links to until then, use **Put on the
  board** in its settings.
- If the new version does not start, the old one comes back by itself.

ShackPatch can only replace itself in a folder where you may write, such as Documents. If it says that
it cannot, download the new `shackpatch.exe` yourself and put it over the old one.

## If something does not work

- **A PC is not found.** Both PCs must be on the same network and have ShackPatch open. Check
  the firewall line in Settings on both. Otherwise fill in that PC's address under Advanced.
- **"... cannot hear this PC"**: the firewall on that other PC is in the way.
- **"... is on, but not in this station"**: it left, or one of the two has a new station key. Add it
  again with a code. If you did neither, the firewall on that PC may be in the way.
- **"... runs an older ShackPatch"** or a **newer** one: put the same version on all PCs.
- **"Update ...: 0.2.0 links to one PC at a time"**: click Update on that PC.
- **"This line comes from ... To send it to ..., plug it in on ..."**: lines are not passed on. Go to the
  PC that is named, and send it to the third PC from there.
- **"A station can have 6 PCs"**: see [The station](#the-station).
- **"That code is no longer valid"**: another PC used it, or it was stopped. Click **Add a PC** again.
- **The new PC does not ask for the code**: click **Join with a code** there. If the strip still does
  not name the PC that shows the code, it cannot be found. See the first point.
- **"The station key in these settings only works for ..."**: the settings came from another PC or
  Windows user. Pair this PC again.
- **Sound drops out** on Wi-Fi: raise the buffer, or use a network cable. If it happens when the PC is
  very busy, close other programs.
- **The window does not open**: start it with `shackpatch --opengl`.

---

[Back to the front page](../README.md)
