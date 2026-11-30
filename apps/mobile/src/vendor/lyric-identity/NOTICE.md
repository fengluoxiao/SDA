# Lyric identity comparison helpers

SDA bundles selected, minified exports from:

- [WanaKana 5.3.1](https://github.com/WaniKani/WanaKana), MIT: kana to romaji.
- [OpenCC.js 1.4.2](https://github.com/nk2028/opencc-js), MIT, with Apache-2.0 dictionary data: traditional/simplified comparison.
- [pinyin-pro 3.29.5](https://github.com/zh-lx/pinyin-pro), MIT: Mandarin artist-name comparison, disabled for Japanese references.

The original license texts and OpenCC third-party notices accompany this file.
SDA's changes are export selection, bundling and minification, with lazy wrappers
so a normal Japanese lookup does not load the Mandarin dictionary.
These helpers produce comparison keys only. They do not translate lyrics,
generate word timestamps, change displayed text, or persist song data.

Rebuild from the repository root with `node scripts/build-lyric-identity.mjs`.
This developer-only command downloads exact npm archives, verifies the pinned
SHA-512 integrity, and bundles them using the repository's installed esbuild.
`provenance.json` records package pins, generated SHA-256 hashes and wrapper hash.
Generated files are checked in; application packaging neither downloads nor
rebuilds these libraries.
