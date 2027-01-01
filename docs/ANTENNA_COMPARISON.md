# Antenna and power comparison

The **Antenna and power comparison** window (`v1.6.0` #3) compares two transmit states, such as
"Dipole" and "Vertical" or "Dipole" and "Dipole 10 W". It uses reports of the operator's own callsign
from PSK Reporter and from RBN skimmers. The program sends no new query, switches nothing in the radio
and transmits nothing: the operator says what is connected now.

Code: `src/core/antenna_compare.rs` (method and statistics), `src/gui/app_antenna_compare.rs`,
`src/gui/antenna_compare_view.rs`.

## Sources

| Fact | Source (read 2026-12-25) |
|---|---|
| A node that has spotted a station ignores it for 10 minutes, unless the station moves by 300 Hz or more between transmissions. A station must send `CQ` or `TEST` and its callsign several times. | Reverse Beacon Network, "How to get spotted": <https://www.reversebeacon.net/pages/How+to+get+spotted+by+the+RBN+44> |
| The difference of SNR at the same receiver in the same time interval cancels the path loss. One difference has a standard deviation of about 3 dB, so many pairs are needed. | J. Zander, "Simple HF antenna efficiency comparisons using the WSPR system", arXiv 2209.08989: <https://arxiv.org/pdf/2209.08989> |

Zander uses two transmitters at the same time. SPLogbook compares transmissions made **one after the
other**, so the difference also contains the change of propagation. The window always says so and
advises several switches both ways (A-B-A-B).

## Method

1. **Reports.** Collecting is off after every start. When it is on, the reports of the last 24 hours are
   kept in memory only, at most 10,000 of them.
2. **State.** Every switch is saved with its time. Before the first choice the state is unknown and the
   reports are not used.
3. **Accuracy of time.** A report closer to a switch than the accuracy of its time is left out and counted:

   | Source | Margin | Reason |
   |---|---|---|
   | RBN | 90 s | a cluster line has the time in whole minutes (`HHMMZ`); the program uses the time of arrival, which includes decoding and the way through the nodes |
   | PSK Reporter | 30 s | `flowStartSeconds` has seconds, but the report covers a whole transmit period (15 s in FT8) and the clock of the receiver may be off |
   | PSK Reporter: WSPR, JT65, JT9 | 120 s | transmit periods of one or two minutes |
   | PSK Reporter: FST4, FST4W, Q65 | 300 s | the report does not say which period was used; common periods reach five minutes |

4. **Pair.** Two reports with the same source, receiver, transmitted callsign, band and mode, a different
   state, and at most 15 minutes apart (can be changed, up to 60). Each report is in at most one pair; the
   nearest reports are paired first. The order of the data does not matter. SNR from PSK Reporter and from
   RBN is measured differently, so the two sources never make a pair or a common result.
5. **Result** for each band and source: first the median of the differences at each receiver, then the
   median over the receivers. One busy skimmer is one vote. The window also shows the middle half of the
   results, the number of pairs and receivers, how many receivers heard A better, B better or no
   difference, and eight directions.
6. **Verdict.** With fewer than 6 receivers that have a difference the answer is "too few data". One state
   is called better only when the exact two-sided sign test over the receivers gives p < 0.05. Otherwise
   there is "no clear difference".

## Limits

- The place of an RBN skimmer is the centre of its country, so the directions for RBN are approximate.
- A change of propagation, fading, a change of power that was not entered, or another antenna position
  looks the same as a difference between antennas.
- FST4 and FST4W periods of 15 and 30 minutes exceed the margin above: with them, wait for a full period
  after a switch.
- Several bands, sources and directions are tested at the same time; now and then one of them shows a
  "better" state by chance.

## Antenna in the log

A separate switch, off by default, writes the antenna of the chosen state to `MY_ANTENNA` of new QSOs from
the entry form and the contest window. It works only while collecting is switched on and a state is chosen. The note (such as the power) is not written. Imported QSOs and QSOs
saved earlier are not changed.
