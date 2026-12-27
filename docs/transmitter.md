# The transmitter switch

How ShackPatch keeps sound away from your transmitter until you say so, and what it does not do.

![The output to the radio has a red frame and a switch that says safe](images/transmit-safe.png)

An output marked as transmitter has a red frame and stays silent until you click **Transmit, safe**
on it, which then turns to **Transmit, armed**. It goes back to safe when:

- ShackPatch starts, or the board changes, also when another PC of the station picked it;
- its cord is pulled, or another one is plugged in;
- a PC that sends sound to it closes ShackPatch or leaves the station, or no sound arrives for ten
  seconds;
- the device is unplugged.

This guards against sound you did not mean to send. It does not key the transmitter or stop it from
being keyed, and other programs can still play to the same output. If the radio transmits on sound
(VOX), keep Windows' own sounds away from that output.

---

[Back to the front page](../README.md)
