@file:OptIn(ExperimentalJsExport::class)

import com.mocharealm.accompanist.lyrics.core.model.ISyncedLine
import com.mocharealm.accompanist.lyrics.core.model.karaoke.KaraokeLine
import com.mocharealm.accompanist.lyrics.core.model.synced.SyncedLine
import com.mocharealm.accompanist.lyrics.core.parser.*
import kotlinx.serialization.json.*

private fun lineJson(line: ISyncedLine): JsonObject = buildJsonObject {
    put("startMs", line.start); put("endMs", line.end)
    when (line) {
        is KaraokeLine -> {
            put("text", line.syllables.joinToString("") { it.content })
            put("alignment", line.alignment.name)
            put("vocal", if (line is KaraokeLine.AccompanimentKaraokeLine) "background" else "lead")
            line.translation?.let { put("translation", it) }
            line.phonetic?.let { put("romanization", it) }
            putJsonArray("words") { line.syllables.forEach { word -> add(buildJsonObject {
                put("text", word.content); put("startMs", word.start); put("endMs", word.end)
            }) } }
            if (line is KaraokeLine.MainKaraokeLine) {
                putJsonArray("background") { line.accompanimentLines?.forEach { add(lineJson(it)) } }
            }
        }
        is SyncedLine -> {
            put("text", line.content)
            line.translation?.let { put("translation", it) }
            line.phonetic?.let { put("romanization", it) }
            putJsonArray("words") {}
        }
    }
}
@JsExport
fun parseAccompanistLyrics(content: String, format: String): String = buildJsonArray {
    val parser: ILyricsParser = when (format) {
        "lrc" -> EnhancedLrcParser
        "yrc" -> NeteaseYrcParser
        "krc" -> KugouKrcParser
        "lys" -> LyricifySyllableParser
        "ttml" -> TTMLParser()
        else -> AutoParser()
    }
    parser.parse(content).lines.forEach { add(lineJson(it)) }
}.toString()
fun main() {}
