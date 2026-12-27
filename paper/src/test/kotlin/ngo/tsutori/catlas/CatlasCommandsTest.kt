package ngo.tsutori.catlas

import kotlin.test.*

class CatlasCommandsTest {
    private val jobs = mutableListOf<Pair<String, Boolean>>()
    private val control = object : RenderControl {
        override val worldNames = setOf("My World", "world")
        override var status = "Idle"
        override fun queue(world: String, full: Boolean) = jobs.add(world to full)
        override fun cancel() { status = "Cancelled" }
    }
    private var active: RenderControl? = null
    private val commands = CatlasCommands({ active }) {
        active = control
        "Reloaded"
    }

    private fun runCommand(input: String): String {
        val replies = mutableListOf<String>()
        assertTrue(commands.execute(input) { replies.add(it) })
        return replies.single()
    }

    @Test fun reloadRefreshesCommandsAndSuggestions() {
        assertTrue(runCommand("status").contains("inactive"))
        assertEquals(listOf("reload", "render"), commands.suggestions("re"))
        assertTrue(commands.suggestions("render ").isEmpty())
        assertEquals("Reloaded", runCommand("reload"))
        assertEquals(listOf("World"), commands.suggestions("render My W"))
        assertEquals("Idle", runCommand("status"))
        runCommand("cancel")
        assertEquals("Cancelled", runCommand("status"))
    }

    @Test fun routesRenderAndUpdate() {
        active = control
        runCommand("RENDER My World")
        runCommand("update world")
        assertEquals("World not enabled: missing", runCommand("render missing"))
        assertEquals(listOf("My World" to true, "world" to false), jobs)
    }

    @Test fun invalidSyntaxShowsUsage() {
        for (input in listOf("", "unknown", "render", "update", "status extra", "reload extra")) {
            assertFalse(commands.execute(input) { fail("Unexpected reply for $input") })
        }
    }
}
