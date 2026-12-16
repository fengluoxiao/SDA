# Sony WH-1000XM5 broad output compensation

Source: AutoEq, revision `7ae0f56d53074872b028649617a22bbb4232feb7`,
oratory1990 over-ear Sony WH-1000XM5 result, under the accompanying MIT license.
The published parametric EQ and exact derivation are included alongside this file.

SDA uses only the broad 105 Hz shelf, 173 Hz bell and 1327 Hz bell at 60% of
their published gains, with a fixed -2 dB headroom allowance. It does not use the
narrow higher-frequency bands or 10 kHz shelf. This is a conservative partial
correction, not the complete AutoEq curve or an individual headphone calibration.
Identical coefficients process both ears after binaural merging. Processing
does not crossfeed, infer head movement, analyse music, or persist PCM.

Two public source curves (oratory1990 and Rtings B&K 5128 over-ear) are retained
in the offline verification fixtures with their original measurement targets.
Frequency-response results describe those fixtures, not a listening guarantee.
Sony app EQ, powered state, adaptive ANC, firmware, seal and individual fit can
change the response and cannot be read from iOS's audio route information.

Automatic selection uses an explicit user configuration bound to the exact iOS
output-port UID. The device name is display-only. The binding is resolved on
native route/lifecycle events and settings actions; opening an audio file uses
the already selected profile. A UID is not a public Bluetooth MAC address or a
model number. Re-pairing or OS changes may require confirming the binding again.
