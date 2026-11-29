# Accompanist Lyrics Core

This directory includes the compiled JavaScript distribution of
`com.mocharealm.accompanist:lyrics-core:0.5.1`, by the Accompanist contributors.
Upstream: https://github.com/6xingyv/accompanist-lyrics-core
UI project: https://github.com/6xingyv/accompanist-lyrics-ui

It includes Kotlin standard-library code (JetBrains and contributors),
Kotlin DOM API compatibility code, and kotlinx.serialization 1.10.0
(JetBrains and contributors). These components are licensed under Apache-2.0;
the complete license is included in LICENSE.txt.

SDA's `SdaLyricsBridge.kt` exports the upstream parsers as JSON. The upstream
parsers are used unmodified. SDA adapts legacy LRC timestamp syntax, offsets
and the resulting model in `accompanist-lyrics.ts`. This integration uses the
parsing core, not the Compose UI or a network lyrics service.

The generated file is checked in: ordinary iOS/Android packaging does not run
Kotlin/JS compilation, install another renderer, or download lyrics at runtime.
There is no song/lyric disk cache in this integration.

To rebuild, run Gradle 8.10.2+ with JDK 17+:

```
gradle -p scripts/accompanist-lyrics-core jsProductionExecutableCompileSync
node scripts/build-accompanist-lyrics.mjs
```

See provenance.json for upstream artifacts and generated-source checksums.
