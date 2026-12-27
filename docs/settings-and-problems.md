# Settings, and what to do when something does not work

What each setting means, and the problems people run into most.

## Settings

| Setting               | Meaning                                                              |
|-----------------------|----------------------------------------------------------------------|
| This PC               | The name the other PC sees. Normally the Windows computer name       |
| Look                  | Light, dark, or whatever Windows uses                                |
| Station               | The PCs that belong together. See below                              |
| Cables on this PC     | The virtual cables, and what each is used for                        |
| Windows Firewall      | Whether the other PC can get in, with a button to allow it           |
| Start with Windows    | Off unless you turn it on                                            |
| Advanced: Buffer      | Sound held in reserve, 40 ms normally. Raise it if sound drops out   |
| Advanced: Port        | 47000 normally                                                       |
| Advanced: Address     | For when a PC is not found by itself                                 |

![Settings, with the list of cables on this PC](images/settings-cables.png)

## The station

- **Add a PC** shows a code. Type it on the new PC within two minutes. After three wrong tries you
  need a new code.
- **New station key** shuts out every other PC. Use it to remove a PC, or when one is lost. Then add
  the PCs that stay again.
- **Leave this station** makes this PC forget the station. It needs a new code to come back.
- A station can have more than two PCs, but the board shows one of them at a time. Choose which with
  **Put on the board**, on both PCs.

[Security](security.md) tells what this protects.

## If something does not work

- **The other PC is not found.** Both PCs must be on the same network and have ShackPatch open. Check
  the firewall line in Settings on both. Otherwise fill in the other PC's address under Advanced.
- **"... cannot hear this PC"**: the firewall on that other PC is in the way.
- **"... is on, but not in this station"**: it left, or one of the two has a new station key. Add it
  again with a code. If you did neither, the firewall on that PC may be in the way.
- **"... runs an older ShackPatch"**: put the same version on both PCs.
- **The new PC does not ask for the code**: click **Join with a code** there. If the strip still does
  not name the PC that shows the code, it cannot be found. See the first point.
- **"The station key in these settings only works for ..."**: the settings came from another PC or
  Windows user. Pair this PC again.
- **Sound drops out** on Wi-Fi: raise the buffer, or use a network cable. If it happens when the PC is
  very busy, close other programs.
- **The window does not open**: start it with `shackpatch --opengl`.

---

[Back to the front page](../README.md)
