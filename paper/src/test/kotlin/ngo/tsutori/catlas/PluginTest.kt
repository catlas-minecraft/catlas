package ngo.tsutori.catlas

import org.bukkit.plugin.PluginDescriptionFile
import org.bukkit.plugin.java.JavaPlugin
import kotlin.test.Test
import kotlin.test.assertEquals

class PluginTest {
    @Test fun loadsPluginDescriptorAndEntryPoint() {
        val description = requireNotNull(javaClass.getResourceAsStream("/plugin.yml")).use {
            PluginDescriptionFile(it)
        }
        assertEquals("1.20", description.getAPIVersion())
        assertEquals("catlas.admin", description.commands.getValue("catlas")["permission"])
        assertEquals(CatlasPlugin::class.java, Class.forName(description.main).asSubclass(JavaPlugin::class.java))
    }
}
