# Virtual cables

How to get sound into and out of a program like WSJT-X.

A program like WSJT-X can only choose from the sound devices that Windows shows. A **virtual
cable** is a pretend sound device with two ends, that leads sound from one program to another. It is
separate software; ShackPatch works with VB-CABLE, VB-CABLE A to D, Hi-Fi Cable, VoiceMeeter and
Virtual Audio Cable. If there is none on this PC, **Get a virtual cable** in Settings opens a web
page where you can find one. ShackPatch installs nothing itself.
Ends that ShackPatch cannot match for certain, like VoiceMeeter's "Out B1", are shown as ordinary
devices without this help.

![A program listens through one cable and talks through another](images/board-shack-pc.png)

Windows shows the two ends as two devices, and their names are easy to mix up. **Input** is where
sound goes in, **Output** is where it comes out:

| You want                             | In ShackPatch                            | In the program                        |
|--------------------------------------|------------------------------------------|---------------------------------------|
| The program hears the radio          | A cord **into** the output "CABLE Input" | "CABLE Output" as its microphone/input |
| The program's sound goes to the radio | A cord **from** the input "CABLE Output" | "CABLE Input" as its speakers/output  |

You need not remember this: the row of a cable says which name to pick, and its panel gives the
whole name. Once a program has opened the cable, the row says so, like "WSJT-X is listening". So if
it keeps saying "Nothing listens yet", the program is set to another device.

**One cable carries sound one way.** A program that listens and talks needs two cables, and a second
program needs its own. Settings, under **Cables on this PC**, shows what each cable is used for.

![The panel of a cable that is used at both ends](images/cable-warning.png)

The second line of a cable's row warns you when something is wrong; click the row for the story:

- **Both ends are used here**: what you put in comes straight out into ShackPatch again. Usually the
  second cable is missing.
- **A loop**: the cable feeds itself.
- **All Windows sounds go in here**: Windows uses the cable as its default speakers, so every ping
  ends up in it, and on air if it leads to the transmitter. Installing a cable can cause this. Choose
  your own speakers in Windows' sound settings; there is a button to open them.
- **Mixes 2 sounds**: two cords go into one cable. That is allowed, and the program hears both.

A program that closes its sound while it is silent, as some do between transmissions, stays listed
as "is quiet now" for as long as it runs.

---

[Back to the front page](../README.md)
