# Settings, and what to do when something does not work

What each setting means, and the problems people run into most.

## Settings

| Setting               | Meaning                                                              |
|-----------------------|----------------------------------------------------------------------|
| This PC               | The name the other PC sees. Normally the Windows computer name       |
| Look                  | Light, dark, or whatever Windows uses                                |
| The other PC          | Link to a PC that was found, or unlink                               |
| Cables on this PC     | The virtual cables, and what each is used for                        |
| Windows Firewall      | Whether the other PC can get in, with a button to allow it           |
| Start with Windows    | Off unless you turn it on                                            |
| Advanced: Buffer      | Sound held in reserve, 40 ms normally. Raise it if sound drops out   |
| Advanced: Port        | 47000 normally                                                       |
| Advanced: Address     | For when the other PC is not found by itself                         |

![Settings, with the list of cables on this PC](images/settings-cables.png)

## If something does not work

- **The other PC is not found.** Both PCs must be on the same network and have ShackPatch open. Check
  the firewall line in Settings on both. Otherwise fill in the other PC's address under Advanced.
- **"... cannot hear this PC"**: the firewall on that other PC is in the way.
- **"... is on, but not linked to this PC"**: it was unlinked there, or is linked to a third PC.
  Click Link in its settings.
- **Sound drops out** on Wi-Fi: raise the buffer, or use a network cable. If it happens when the PC is
  very busy, close other programs.
- **The window does not open**: start it with `shackpatch --opengl`.

The sound is not encrypted and there is no password. Use ShackPatch on your own network only.

---

[Back to the front page](../README.md)
