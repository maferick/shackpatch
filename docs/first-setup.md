# Your first setup, step by step

One station from nothing to FT8 on the air. The station is made up, but the steps are the real ones. If yours
looks like it, follow along and use your own names.

| PC           | Where it is  | What is on it                                        |
|--------------|--------------|------------------------------------------------------|
| **RADIO-PC** | In the shack | The radio, through a USB sound interface             |
| **DESK-PC**  | In the house | WSJT-X, and you                                      |

The radio's sound goes to WSJT-X, and the sound of WSJT-X goes back to the radio.

**ShackPatch carries sound and nothing else.** It does not tune the radio, and it does not switch it to
transmit. In this station the interface does that: it has VOX, which means it switches the radio to transmit
when it hears sound. The band and the frequency are set on the radio by hand.

The pictures come from a test setup with pretend devices. Your device names will differ, and your WSJT-X will not
play all the time, as it does there. Nobody has walked this exact path with a real radio yet: if a step does
not match what you see, [tell us](https://github.com/maferick/shackpatch/issues).

## 1. What you need

- Two PCs with Windows 11 on the same home network.
- The radio, connected to RADIO-PC and working there: you can receive and transmit with it on that PC.
- On DESK-PC: [WSJT-X](https://wsjt.sourceforge.io/wsjtx.html), and one free virtual cable,
  [VB-CABLE](https://vb-audio.com/Cable/).

**Why a cable, and why only there?** WSJT-X can only listen to a sound device that Windows shows. The cable is a
pretend sound device that ShackPatch can play into. RADIO-PC has the real radio, so it needs none.

To install the cable: unpack the whole download, run its setup program as administrator, and restart the PC.
Then look in Windows' sound settings whether your own speakers are still the default output. While you are there,
set both sides of the cable, **CABLE Input** and **CABLE Output**, to the same setting; the WSJT-X guide recommends 48000 Hz.

## 2. Put ShackPatch on both PCs

1. Download `shackpatch.exe` from the [Releases page](https://github.com/maferick/shackpatch/releases) and put it in
   a folder of its own on each PC, such as `Documents\ShackPatch`. Double-click it.
2. **Windows may stop it** with "Windows protected your PC". That is because ShackPatch has no paid signature, so
   Windows does not know who made it. If you downloaded it from the page above, click **More info** and then
   **Run anyway**.
3. **Windows may ask about the network.** Allow it on **private** networks. Without that, the PCs cannot
   reach each other. If you missed the question, a line in the window says that Windows Firewall is keeping other
   PCs out: click **Let other PCs in** there.

You now have this on both PCs:

![RADIO-PC just after the start, not in a station yet](images/setup-01-first-start.png)

RADIO-PC says **No virtual cable**. That is fine: it needs none.

## 3. Link the two PCs

1. On **RADIO-PC**, click **Start a station**, type a name such as your call sign, and click **Start**.
2. Click **Add a PC**. A code appears. It works for two minutes.

   ![RADIO-PC shows a code of six digits](images/setup-02-code.png)

3. On **DESK-PC**, ShackPatch asks for the code by itself. Type it and click **Join**.

   ![DESK-PC with the code typed in](images/setup-03-join.png)

**You should see** a green dot and **Linked, network steady** at the top on both PCs. On RADIO-PC, click **Close**
under "DESK-PC has joined the station."

## 4. RADIO-PC: say which devices are the radio

An interface has two devices: an input with the sound the radio receives, and an output to the transmitter.
Many of them are called "USB Audio CODEC". Not sure which input it is? Tick **Show sound levels**, and see
whose bars follow the radio.

1. Click **Pin** at the input of the radio. Then click the row itself, and type `Radio receive` under **Your
   name for it**. Click beside the panel to close it.
2. Click **Pin** at the output to the radio. Click the row, type `Radio transmit`, and tick **This goes to the
   transmitter**.

   ![The output to the radio, with its own name and marked as transmitter](images/setup-04-transmitter.png)

3. Click **Done**. The devices you did not pin fold away.

**You should see** green bars at **Radio receive**, and a red frame with **Transmit, safe** around **Radio
transmit**.

## 5. DESK-PC: pin the cable and WSJT-X

1. Start WSJT-X. It comes up in the list **Sound from programs, no cable needed**.
2. Click **Pin** at **Sound from WSJT-X**, and at the output **CABLE Input**. Then click **Done**.

![DESK-PC with the cable and WSJT-X pinned](images/setup-05-desk-pins.png)

## 6. From the radio to WSJT-X

1. On **RADIO-PC**, drag a cord from the round jack of **Radio receive** to the jack of **Send to DESK-PC**.

   ![RADIO-PC sends the radio's sound to DESK-PC](images/setup-06-radio-sends.png)

2. On **DESK-PC**, **Radio receive** now arrives at the top left. Drag a cord from it to **CABLE Input**.

   ![The sound goes into the cable, but nothing listens to it yet](images/setup-07-nothing-listens.png)

   The row tells you what is left to do: *Nothing listens yet. Pick "CABLE Output" there.* "There" is WSJT-X.
3. In WSJT-X, open **File**, **Settings**, and the tab **Audio**. Under **Soundcard**, set **Input** to
   **CABLE Output**. It sounds the wrong way round, but these are the two ends of one cable: what goes in at
   CABLE Input comes out at CABLE Output.
4. Set **Output** to the PC's own speakers while you are there. Step 7 says why. Click **OK**.

**You should see** "WSJT-X is listening" at the cable:

![WSJT-X listens to the cable](images/setup-08-listening.png)

In WSJT-X, **Monitor** must be green. Set the radio to upper sideband (USB) and an FT8 frequency, and pick the
same band in WSJT-X. When the band is open, stations show up under **Band Activity** within a minute.

## 7. From WSJT-X to the radio

WSJT-X plays to the speakers of DESK-PC, and ShackPatch takes its sound from there. So you do not hear the
tones, **turn the speakers down or mute them**. That makes no difference to what ShackPatch gets. Do not turn
down WSJT-X itself in the Windows volume mixer: that does.

Why not send it to the radio or the cable? The radio is on the other PC, so it is not in the list. And in the
cable, WSJT-X would hear itself.

1. In WSJT-X, open **File**, **Settings**, and the tab **Radio**. Set **Rig** to **None** and **PTT Method** to
   **VOX**, because in this station WSJT-X does not control the radio. On the tab **General**, your call sign
   belongs in **My Call**.
2. On **DESK-PC**, drag a cord from **Sound from WSJT-X** to **Send to RADIO-PC**.

   ![DESK-PC with both cords](images/setup-09-desk-both.png)

3. On **RADIO-PC**, **Sound from WSJT-X** arrives at the top left. Drag a cord from it to **Radio transmit**.

   ![RADIO-PC with both cords; the one to the transmitter is safe](images/setup-10-radio-safe.png)

The cord to the transmitter is dashed and says *safe*. Nothing can go on the air yet, so this is the moment to
test. Click **Tune** in WSJT-X, which plays a steady tone. **You should see** the bars at **Sound from WSJT-X**
light up on both PCs, and stay dark at **Radio transmit**. Click **Tune** again to stop.

## 8. Save it

On RADIO-PC, click **Board: Default** at the top right, then **Save as new**. Type `FT8`, tick **For the whole
station**, and click **Save**.

![The new board FT8, for the whole station](images/setup-11-save.png)

Both PCs are now on the board FT8, each with its own cords. ShackPatch remembers them when it stops. If you
make another board later, for voice perhaps, one click on **FT8** on either PC brings all of this back.

## 9. On the air

Do this at RADIO-PC, where you can see the radio.

1. Set the power of the radio low for the first try.
2. Click **Transmit, safe**. It turns into **Transmit, armed**.

   ![RADIO-PC is armed: the sound goes to the radio](images/setup-12-armed.png)

3. Click **Tune** in WSJT-X. The radio should go to transmit, and back to receive when you click it again.
   Bring a helper, or walk: WSJT-X is on the other PC.
4. Set the level with the **Pwr** slider in WSJT-X: from its highest point down, until the power of the radio
   just starts to drop.

Now you can answer somebody from DESK-PC.

- **Arming is always done by hand, at RADIO-PC.** The switch goes back to safe when ShackPatch starts, when the
  board changes, and within ten seconds after WSJT-X or DESK-PC is off.
- **Click Transmit, armed when you stop.** That makes it safe again.
- **You can close the window on both PCs.** ShackPatch keeps running as an icon by the clock. On RADIO-PC it is a
  red TX while the transmitter is armed. Right-click the icon to quit.
  [More about the icon](settings-and-problems.md#closing-the-window)
- The switch only holds back sound from ShackPatch. [The transmitter switch](transmitter.md) says what it does
  not do. With VOX, every sound that Windows plays to the interface goes on the air, so keep the default output
  of RADIO-PC on its own speakers.

## If it does not work

- **DESK-PC does not ask for the code.** Both PCs must be on the same network, with ShackPatch running. Look under
  **Windows Firewall** in **Settings** on both.
- **"Nothing listens yet" does not go away.** WSJT-X is set to another input. It must be **CABLE Output**, not
  CABLE Input.
- **WSJT-X listens and the bars move, but nothing is decoded.** Look at the cable in ShackPatch: if its row says
  *Its two sides are set differently*, set both the same in Windows' sound settings. Check the band, the frequency and USB on the
  radio. Then check the clock of DESK-PC: FT8 needs it right to within a second.
- **The bars at Sound from WSJT-X stay dark while it transmits.** The program is muted in the Windows volume mixer.
  Set its slider to 100.
- **The bars at Radio transmit light up, but the radio does not transmit.** ShackPatch has done its part. Look at the
  VOX of the interface, and at its level.

More in [If something does not work](settings-and-problems.md#if-something-does-not-work).

---

[Using the board](getting-started.md) tells what else you can do with it. [Back to the front page](../README.md)
