package io.github.jfms7s.padelscore.local.engine

import io.github.jfms7s.padelscore.net.Team
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@Serializable
private data class EngineVector(
    val name: String,
    val rules: SetRules,
    val start: Start,
    val events: String,
    val steps: List<JsonElement>,
)

// Rules and starts the Rust engine refuses; `error` is its RulesError.
@Serializable
private data class InvalidCase(
    val name: String,
    val rules: SetRules,
    val start: Start,
    val error: String,
)

@Serializable
private data class EngineVectors(val vectors: List<EngineVector>, val invalid: List<InvalidCase>)

// WireJson minus its leniency: a field the Rust Score gains must fail here until the port has it.
private val StrictJson = Json {
    ignoreUnknownKeys = false
    classDiscriminator = "kind"
    explicitNulls = false
}

// The Rust engine's own outputs (crates/scoring/tests/engine_vectors.rs): the port must match every step.
class EngineVectorsTest {
    private val file: EngineVectors by lazy {
        val text = checkNotNull(javaClass.classLoader?.getResource("engine-vectors.json")) {
            "missing test resource engine-vectors.json"
        }.readText()
        StrictJson.decodeFromString(EngineVectors.serializer(), text)
    }
    private val vectors: List<EngineVector> get() = file.vectors

    @Test
    fun port_matches_every_engine_vector() {
        assertTrue(vectors.isNotEmpty())
        for (v in vectors) {
            val m = checkNotNull(SetsMatch.create(v.rules, v.start)) { "${v.name}: rejected rules or start" }
            assertEquals("${v.name}: one step per event", v.events.length, v.steps.size)
            v.events.forEachIndexed { i, c ->
                // `t` calls time, which ends an unlimited match.
                val event: () -> Boolean = when (c) {
                    'a' -> ({ m.apply(Team.A) })
                    'b' -> ({ m.apply(Team.B) })
                    't' -> ({ m.end() })
                    else -> error("${v.name}[$i]: unknown event $c")
                }
                val step = v.steps[i]
                if (step is JsonObject && "error" in step) {
                    val before = m.score()
                    // The port only says no; which refusal it is follows from the rules and the event.
                    val kind = if (c == 't' && v.rules.sets != SetsFormat.UNLIMITED) "not_timed" else "match_over"
                    assertEquals("${v.name}[$i]", JsonPrimitive(kind), step["error"])
                    assertFalse("${v.name}[$i]", event())
                    assertEquals("${v.name}[$i]", before, m.score())
                } else {
                    assertTrue("${v.name}[$i]", event())
                    assertEquals("${v.name}[$i]", StrictJson.decodeFromJsonElement(EngineScore.serializer(), step), m.score())
                }
            }
        }
    }

    @Test
    fun port_rejects_every_invalid_rule_set_and_start() {
        assertTrue(file.invalid.isNotEmpty())
        for (c in file.invalid) {
            assertNull("${c.name}: accepted", SetsMatch.create(c.rules, c.start))
        }
    }

    @Test
    fun vectors_cover_every_rule_set_and_start() {
        assertEquals(12, vectors.map { it.rules }.distinct().size)
        assertEquals(8, vectors.map { it.start }.distinct().size)
    }
}
