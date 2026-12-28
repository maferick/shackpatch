# Security

What ShackPatch protects, what it does not, and how. This design has **not been reviewed by a
security professional**, and the two libraries it relies on have not had an independent audit
either.

**Found a security problem?** Tell us privately: open
[Report a vulnerability](https://github.com/maferick/shackpatch/security/advisories/new) on GitHub. Only the
maintainer sees it. Please do not put it in a public issue.

## In plain words

PCs that work together form a **station**. All its members hold the same secret, the station key. A
PC gets it by typing a six-digit code that another member shows. You do this once per PC.

**Protected.** Somebody on the same network without the station key cannot:

- link to your PCs, or make a line or a member appear;
- listen to the sound, or read the names of your lines;
- send sound to your outputs, or change anything on your board;
- hear anything in a recording of your network traffic, or play it to you later.

A code works for two minutes, for one PC, and dies after three wrong tries. So a guesser has three
chances in a million each time you show a code. Somebody who pretends to be the PC that shows the code
gets one more guess each time you type it. Recording the pairing does not help to find the code
afterwards.

**Not protected.**

- **What a stranger can see**: that ShackPatch runs, the name of each PC, that one is showing a code,
  and how much is sent and when. The name that Windows gave the PC can be seen too, also if you chose
  another one in ShackPatch.
- **Being disturbed.** Somebody on your network can flood or block it, so that the sound stops, or
  waste your code with wrong tries. Somebody who gets in between two PCs can also hold sound back for a few
  seconds. They still do not get in, and cannot hear or change it.
- **A member PC in the wrong hands.** Whoever controls it is a member and can do what it can,
  including pretending to be another member. The same goes for someone at the keyboard.
- **Other members.** They can do more to each other than send sound. Any member can switch all PCs to
  another station board, and rename or delete one, on every PC. It cannot see the cords on another PC or
  plug any in, and it cannot arm a transmitter there: a switch makes every transmitter safe. But the
  cords you keep on a station board start when a member picks it. And when a member stops sending a
  line, the cords of that line go on your PC too.
- **Your own boards** stay yours. If a member makes a station board with the same name, yours gets "(this PC)"
  behind its name, and only you can switch to it. Only the board you are using at that moment becomes the
  station's board, if it has that name and the station uses it.
- **The settings file, for the same Windows user.** Windows locks the station key in
  `shackpatch.json` to your account on that PC. On another PC the file is no use. But another program
  that runs under your own account can open it. The rest of the file is plain text: which outputs are
  transmitters, your boards, and the names and network addresses of the PCs in the station.
- **The sound outside ShackPatch**: virtual cables, other programs, the radio.

**Which networks.** ShackPatch listens on every network this PC is connected to, also a second one or a
VPN. The button **Let other PCs in** makes one rule in Windows Firewall: PCs on the same network as this
one may reach ShackPatch, on its own port and nothing else. The rule is for home, work and public networks,
because Windows calls most home networks public. So on a laptop it also counts in other places. If Windows
was told before to block ShackPatch, the button turns those blocking rules off.

**Where to keep the program.** Give it a folder of its own that other accounts on the PC cannot write to.
Documents is fine: `Documents\ShackPatch`. Not Downloads, and not a folder straight under `C:\`. Whoever can
write in that folder can replace the program, or put a file next to it that Windows loads along with it.

**Updates** come from the project's page on GitHub, over a secure connection that Windows checks, and
have to match the checksum that GitHub gives. There is no separate signature by the maker. So
whoever controls that GitHub account controls what an update contains. Nothing is installed without
your click, and you can turn the daily check off. More [below](#updates).

**If a PC is lost, or should not belong any more**, click **New station key** in the settings of a PC
that stays, and add the others again. Just taking a PC off the list would not help, because it would
still know the old key. The new key also ends whatever the lost PC did to the list of boards.
**Leave this station** makes a PC forget its own key.

## Exactly

For readers who know cryptography. The code is in `src/core/wire.rs`, `secure.rs` and `pairing.rs`,
and in `src/app/secret.rs`. ShackPatch contains no cipher, hash or key exchange of its own:

| Library | Used for | Licence |
|---|---|---|
| [`snow`](https://crates.io/crates/snow) 0.10 | the Noise protocol | Apache-2.0 or MIT |
| [`spake2`](https://crates.io/crates/spake2) 0.4 | key exchange from the code | Apache-2.0 or MIT |
| Windows DPAPI | the station key in the settings file | |
| Windows, through `getrandom` | all random numbers | |

Numbers are little-endian. Every datagram starts with `SHPK`, the version (2) and one byte for its
kind.

### Station key and members

The station key is 32 random bytes. In the settings it is stored as the output of
`CryptProtectData` for the current user, with the fixed text `ShackPatch station key` as extra
entropy.

Whoever proves to have the key is a member. Members are told apart by an id they state themselves
inside the protected part, so members can imitate each other. There is no key per PC.

### Sessions

Each pair of members has its own session and talks directly; nothing goes through a third PC. It is `Noise_NNpsk0_25519_ChaChaPoly_SHA256`, with the station
key as pre-shared key and `ShackPatch 2 session` as prologue.

| Kind | Clear | Protected |
|---|---|---|
| 2, start | one-time public key | JSON: sender's id, receiver's id, session number to use |
| 3, answer | session number, one-time public key | JSON: sender's id, session number to use |

- The first message only decrypts with the station key, so a stranger costs one failed decryption.
  A start meant for another id is ignored.
- Both sides add a fresh one-time key. Recorded traffic therefore stays closed if the station key
  leaks later. The exception is the text in the first message, which only the station key protects.
  It holds two ids and a number.
- A recorded start can be sent again. The receiver cannot know that after a restart and answers it,
  but does not use the new session until something valid arrives in it, which takes the one-time
  secret of the original sender. In one run, each start is answered once, as long as it is among the
  last 65,536 or so.
- There is no renewal of keys while a session is in use. A new session is started after three seconds
  without a valid message, and one that had none for ten seconds is over. At most two confirmed and
  four unconfirmed sessions per member are kept.
- An id has 1 to 120 characters, without control characters. Ids that are not on the list of members, which
  anybody with the key can invent, have sessions for four at a time.

### Sound and messages

| Offset | Size | Field |
|---|---|---|
| 0 | 6 | head, kind 4 |
| 6 | 4 | session number, random, chosen by the receiver |
| 10 | 8 | counter |
| 18 | | ChaCha20-Poly1305 ciphertext and 16-byte tag |

- The counter is the Noise nonce. It starts at 0 with new session keys, goes up by one for every
  datagram, and is never stored. A restart makes new keys, so a key and nonce never meet twice. The two
  directions have different keys.
- The first 18 bytes are covered by the tag as associated data.
- The receiver keeps a window of 4096 counters. A counter that was used, or that has fallen out of
  the window (more than about 4000 back), is dropped before decryption. The window only moves after
  the tag proves right.
- Inside, one byte tells sound (2) from messages (1). Messages are JSON: the twice-a-second state,
  which holds the PC's name and program version, its lines and their names, and the boards of the
  station, and a goodbye.
- A second copy of a sound packet is a datagram of its own, with its own counter. The sound packet
  inside has the same number as the first, so the receiver uses only one.
- Sound is not compressed, so packet size does not depend on what is said. When it is sent does.

- Sound only counts while the last state of its sender is less than three seconds old. And when a message
  comes, sound with a lower counter than the message of at least two seconds before it is dropped. So
  sound that was held back is played a few seconds late at most, and never after that.

An address is only believed when a message with a valid tag came from it for the first time. That does not
prove that the member is at that address: somebody in between can pass messages on. They stay sealed, so
that gives no more than delaying and dropping them.

### Boards of the station

- Every hello carries the list of station boards (id, name, whether it ended, time of the last change) and
  the last pick (board, time, id of the PC). Each PC keeps the latest of each. Cords and names of devices
  are not in it, except for the lines a PC offers to the receiver anyway.
- It is only read after the tag proved right, in a session with a member. A PC that left, or was shut out
  by a new station key, has no such session. **Forget** alone does not shut a PC out: with the old key
  it becomes a member again when it comes back, and can then switch boards like any other.
- Names are cut to 30 characters, without control characters and those that turn text around. A
  station has 20 boards at most, and what is more than 40 after PCs were apart is ignored. The last 40 that
  ended are remembered, so that a PC that was off does not bring them back.
- Times are the clocks of the PCs, but always later than what a PC has seen. A member that claims a later
  time wins until the others change something themselves, which is then later still. A time more than a
  hundred years after a PC's own clock is ignored there, so there is always a later one.
- A new station key gives the boards the time of that moment, and forgets the ones that ended.
- A board that is new to a PC has no cords there until it is used for the first time. Then it takes over
  the ones that are in, so that nothing starts or stops.
- A switch from another PC closes every transmitter's gate before the new cords are in, and for one
  second after it, arming is refused, in case the click was meant for the board before.

### Joining with a code

| Kind | From | Content after a random 16-byte number |
|---|---|---|
| 5, ask | new PC | SPAKE2 message, id of the new PC |
| 6, answer | member | SPAKE2 message |
| 7, prove | new PC | first Noise message, with the PC's name |
| 8, welcome | member | second Noise message, with the station key, station name and members |
| 9, no | member | one byte: wrong, dead, over or full. Not protected |

- SPAKE2 is the `spake2` library's Ed25519 group, with the six digits as password and both ids as
  identities. It gives each side one guess per exchange and nothing to test guesses with offline. The
  ids travel readable. An id is a random number and the name that Windows gave the PC.
- Its 32-byte result is the pre-shared key of a `Noise_NNpsk0_25519_ChaChaPoly_SHA256` handshake. The
  prologue is `ShackPatch 2 pairing`, the number, and both SPAKE2 messages with the new PC's id. The
  handshake doubles as key confirmation: the member learns first whether the code was right, and only
  then sends anything made with the result.
- Each exchange can be proved once. A failed proof costs one of three tries. After the third, after
  two minutes, or after one success, the code is gone.
- The library says its arithmetic may not take constant time. Someone would have to measure that
  within the two minutes and three tries of one code.
- The "no" is not protected. Forging it can only make the person typing try again.

### Beacons

Kind 1 is readable JSON: id, name, whether it is an answer, whether this PC shows a code. Anyone can
forge it. It fills the list of PCs seen nearby, at most 64, and nothing else. If a forged beacon
claims the id of a member, that address gets a session start, which only a holder of the station key
can read or answer.

Messages of version 0.1 (`SHKC`) are read for the name, to say that an older version is nearby.

### Updates

- **Asking**: once a day at most, `GET https://api.github.com/repos/maferick/shackpatch/releases/latest`
  with `User-Agent: ShackPatch/<version>`. No cookies, no sign-in, no ids. GitHub does see the
  internet address it comes from. Drafts and pre-releases do not count.
- **Connection**: Windows' own WinHTTP, with its certificates and proxy settings. HTTPS only.
  Redirects are followed only to `github.com` and `githubusercontent.com` and hosts below those.
- **What is used of the answer**: version number, size and SHA-256. ShackPatch makes the addresses
  itself from the version number, and shows no text from GitHub.
- **Installing**: the size and SHA-256 must match, and the program must tell the right version when
  asked. The checksum is looked at once more after the file is closed, and from then on nobody can write
  to it. Then it takes the place of the old one in a single step. The old one is kept until the
  new one shows its window, and comes back if that does not happen within a minute.
- **Not covered**: the checksum comes from the same place as the program, so it protects against
  damage and not against whoever can publish a release. An update is not checked again by
  Windows SmartScreen, as a download in a browser is. Other programs under your own account can
  replace `shackpatch.exe` at any time, with or without this.
- If the PC goes off in the seconds after a new version was put in place that then turns out not to
  start, the old one is still there as `shackpatch.old.exe`.

### Known limits

- Members are equal, and one can imitate another. One that goes wrong can keep switching the boards of
  all. A new station key stops it, on the PCs that get the new key.
- `snow` does not wipe its keys from memory when a session ends.
- Strangers can fill the list of PCs seen nearby with invented ones, so that a real one does not show
  up while they do.
- A repeated or forged message can make the strip say something wrong about a PC that is not linked,
  such as "is on, but not in this station". It cannot make it say linked.
- Strangers can use up a little of the processor. Their messages wait in a short queue apart from
  the sound, and what does not fit is dropped. Each member on the list has such a limit too, so that one
  that goes wrong does not crowd out the others. Whoever has the key but is not on the list shares the
  limit of the strangers. A member can still flood the network itself.
- The limit of six PCs is not a protection. It keeps the station to a size that has been thought about.

### Trying it

`tools/outsider.rs` plays an attacker who stands between two running copies: it records, changes,
repeats and forges messages, and tries codes. See [For developers](for-developers.md).

---

[Back to the front page](../README.md)
