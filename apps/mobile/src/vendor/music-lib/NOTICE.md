# music-lib QRC decoder

The QRC decoder is adapted from `lyrics/qrc_des.go` in guohuiyuan/music-lib,
commit `7c384c2e7e2deafbb75d2e38711a931f50689903`:
https://github.com/guohuiyuan/music-lib

Original authors: music-lib contributors. License: GNU Affero General Public
License version 3; the complete text is included in LICENSE.txt. SDA's JavaScript
adaptation and corresponding source are distributed in this directory. Changes:
JavaScript typed arrays/unsigned bit operations, response-size bounds, and
key-schedule reuse within each decoding chunk. No Go or desktop runtime is needed.

`qrc-lyrics.ts` uses fflate 0.8.3, by Arjun Barrett and contributors, under the
included MIT license in FFLATE-LICENSE.txt. Inflation is streamed with a bounded
output size. Lookup sends song metadata only; neither audio nor lyric responses
are uploaded/stored as a persistent song cache.
