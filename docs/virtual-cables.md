# Programs and virtual cables

How to get sound into and out of a program like WSJT-X, and when you need a virtual cable for it.

**The short answer: one free cable is enough for most people.**

| You want                            | What you use                                          | Cable needed? |
|-------------------------------------|-------------------------------------------------------|---------------|
| A program's sound goes to the radio | The input **Sound from WSJT-X** (or another program)  | No            |
| A program hears the radio           | A virtual cable                                       | Yes, one      |

On the board you see at a glance which is which:

![A program, a cable and an ordinary microphone next to each other](images/three-kinds.png)

- **Program, no cable**: the sound of one program, taken straight from Windows.
- **Virtual cable**: one end of a cable.
- **No mark**: a real device, such as a radio interface or a headset.

## The program talks: no cable

Open **Sound from programs, no cable needed** below the inputs. Programs that play sound are there, and so are
WSJT-X, Fldigi and some others as soon as they run. Drag a cord from **Sound from WSJT-X** to where it should
go. You get that program only, and no pings from Windows.

**Where do I let WSJT-X play?** To an output you do not listen to, such as your PC's own speakers with the
sound turned off. Good to know:

- Muting or turning down that **output** makes no difference to ShackPatch.
- Muting or turning down the **program** in the Windows volume mixer does. Leave its slider at 100.
- Do **not** pick the radio itself: the sound then goes on air past the transmit switch in ShackPatch.
- Do **not** pick the cable that the program listens to: it would hear itself.

**A web page inside a program**, such as a web receiver, goes by the name of that program. A cord from an older
ShackPatch may still say **Sound from CefSharp.BrowserSubprocess**. It keeps working.

If you close the program, the cord waits and says so. Start it again, and the cord works again. If it runs
twice, you hear both together; to keep them apart, give each its own cable.

This needs Windows 11, or a late version of Windows 10. If your Windows cannot do it, ShackPatch says so in
the list, and you need a second cable instead.

## The program listens: one cable

A program can only listen to a sound device that Windows shows. A **virtual cable** is a pretend sound device
with two ends. Windows shows them as two devices, and the names are easy to mix up:

1. In ShackPatch, drag a cord from the radio to the output **CABLE Input**.
2. In the program, pick **CABLE Output** as its microphone or input.

You need not remember this. The row of a cable says which name to pick, and once a program has opened it, the
row says "WSJT-X is listening". If it keeps saying "Nothing listens yet", the program is set to another device.

**Set both sides of the cable to the same setting in Windows.** Each end has its own, and if they differ, a program
like WSJT-X can show a full waterfall and still decode nothing. Click the row of the cable to see both. To change one,
open that device in Windows' sound settings and look under **Format**, or on the tab **Advanced**.
The WSJT-X guide recommends 48000 Hz.

ShackPatch converts between PCs, so the other PC may have another setting. Rest the mouse on a line that arrives, or
click its cord, to see what its device is set to there.

Several programs can listen to the same cable. You need a **second** cable only when two programs on one PC
must hear different things.

## What does a cable cost?

A cable is separate software. ShackPatch installs nothing itself; **Get a virtual cable** in Settings opens the
page of VB-CABLE.

- **VB-CABLE**, the first one, is free. Its maker asks for a donation if you find it useful.
- **VB-CABLE A+B and C+D** are extra cables. You get them after a donation, and you choose the amount.

ShackPatch also knows Hi-Fi Cable, VoiceMeeter and Virtual Audio Cable. Ends that it cannot match for certain,
like VoiceMeeter's "Out B1", are shown without the help above.

## When a row warns you

Click the row for the whole story. Settings, under **Cables on this PC**, shows what each cable is used for, and
whether you need one at all.

![The panel of a cable that is used at both ends](images/cable-warning.png)

- **Both ends are used here**: what you put in comes straight out into ShackPatch again. For the sound of the
  program, use **Sound from** that program instead.
- **WSJT-X hears itself**: it plays into the cable it listens to. Pick another output in WSJT-X.
- **Its two sides are set differently**: see above. Set both the same in Windows' sound settings.
- **WSJT-X arrives twice**: through a cable and as **Sound from WSJT-X**. Pull one of the two cords.
- **A loop**: the cable feeds itself.
- **All Windows sounds go in here**: Windows uses the cable as its default speakers, so every ping ends up in
  it. Installing a cable can cause this. Choose your own speakers in Windows' sound settings; there is a
  button to open them.
- **Mixes 2 sounds**: two cords go into one cable. That is allowed, and the program hears both.

---

[Back to the front page](../README.md)
