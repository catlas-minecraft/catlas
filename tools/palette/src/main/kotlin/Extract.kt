import java.io.File
import java.net.URLClassLoader
import java.util.zip.ZipFile

// Resolve names by declaring class and parameter signature, including overloaded obfuscated methods.
private class Minecraft(private val loader: ClassLoader, mappings: File) {
    private val names = mutableMapOf<String, String>()
    private val classes = mutableMapOf<String, Class<*>>()
    private val methods = mutableMapOf<String, java.lang.reflect.Method>()
    private val fields = mutableMapOf<String, java.lang.reflect.Field>()
    init {
        var owner = ""
        if (mappings.exists()) mappings.forEachLine { line ->
            if (" -> " in line && !line.startsWith("#")) {
                val key = line.substringBefore(" -> ")
                val value = line.substringAfter(" -> ").removeSuffix(":")
                if (!line.startsWith(" ")) {
                    owner = key
                    names[key] = value
                } else if (owner.startsWith("net.minecraft.")) {
                    names["$owner." + key.substringAfterLast(' ').substringBefore(':')] = value
                }
            }
        }
    }
    private fun type(owner: String) = classes.getOrPut(owner) {
        loader.loadClass(names["net.minecraft.$owner"] ?: "net.minecraft.$owner")
    }
    fun field(owner: String, name: String, target: Any? = null): Any =
        fields.getOrPut("$owner.$name") {
            type(owner).getDeclaredField(names["net.minecraft.$owner.$name"] ?: name).apply { isAccessible = true }
        }.get(target)

    fun call(owner: String, signature: String, target: Any? = null, vararg args: Any): Any? {
        val method = methods.getOrPut("$owner.$signature") {
            val params = signature.substringAfter("(").substringBefore(")").split(',').filter { it.isNotEmpty() }
            val types = params.map { if (it.startsWith("net.minecraft.")) type(it.removePrefix("net.minecraft.")) else Class.forName(it) }
            type(owner).getDeclaredMethod(names["net.minecraft.$owner.$signature"] ?: signature.substringBefore('('),
                *types.toTypedArray()).apply { isAccessible = true }
        }
        return method.invoke(target, *args)
    }

    fun dump(out: File) {
        try { call("SharedConstants", "tryDetectVersion()") } catch (_: NoSuchMethodException) { }
        call("server.Bootstrap", "bootStrap()")
        val registry = try { field("core.registries.BuiltInRegistries", "BLOCK") }
            catch (_: ClassNotFoundException) { field("core.Registry", "BLOCK") }
        val level = field("world.level.EmptyBlockGetter", "INSTANCE")
        val pos = field("core.BlockPos", "ZERO")
        val block = "world.level.block.Block"
        val holder = "world.level.block.state.StateHolder"
        val prop = "world.level.block.state.properties.Property"
        val color = try { type("world.level.material.MapColor"); "world.level.material.MapColor" }
            catch (_: ClassNotFoundException) { "world.level.material.MaterialColor" }
        fun props(state: Any): String {
            val values = call(holder, "getProperties()", state) as Collection<*>
            return values.map { p ->
                val v = call(holder, "getValue(net.minecraft.$prop)", state, p!!)
                val key = call(prop, "getName()", p)
                val value = call(prop, "getName(java.lang.Comparable)", p, v!!)
                "$key=$value"
            }.sorted().joinToString(",")
        }
        out.bufferedWriter().use { writer ->
            for (b in registry as Iterable<*>) {
                val id = call("core.Registry", "getKey(java.lang.Object)", registry, b!!)
                val default = props(call(block, "defaultBlockState()", b)!!)
                val definition = call(block, "getStateDefinition()", b)
                val states = call("world.level.block.state.StateDefinition", "getPossibleStates()", definition)
                for (state in states as Iterable<*>) {
                    val c = call("world.level.block.state.BlockBehaviour\$BlockStateBase",
                        "getMapColor(net.minecraft.world.level.BlockGetter,net.minecraft.core.BlockPos)", state, level, pos)!!
                    val index = field(color, "id", c)
                    val rgb = field(color, "col", c)
                    writer.write("$id\t$default\t${props(state!!)}\t$index\t$rgb\n")
                }
            }
        }
    }
}

fun main(args: Array<String>) {
    val (jar, mappings, out) = args.map(::File)
    val files = mutableListOf<File>()
    ZipFile(jar).use { zip ->
        if (zip.getEntry("META-INF/versions.list") == null) files.add(jar)
        else for (entry in zip.entries().asSequence().filter { it.name.endsWith(".jar") }) {
            val file = File("lib${files.size}.jar")
            zip.getInputStream(entry).use { input -> file.outputStream().use { input.copyTo(it) } }
            files.add(file)
        }
    }
    URLClassLoader(files.map { it.toURI().toURL() }.toTypedArray(), ClassLoader.getPlatformClassLoader()).use {
        Thread.currentThread().contextClassLoader = it
        try {
            Minecraft(it, mappings).dump(out)
        } catch (e: Throwable) {
            // Bootstrap redirects System.err to the game logger. Preserve the original failure.
            e.printStackTrace(java.io.PrintStream(java.io.FileOutputStream(java.io.FileDescriptor.err)))
            kotlin.system.exitProcess(1)
        }
    }
    kotlin.system.exitProcess(0)
}
