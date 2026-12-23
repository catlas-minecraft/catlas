package ngo.tsutori.catlas

import java.lang.reflect.Proxy
import org.bukkit.ChunkSnapshot
import org.bukkit.block.data.BlockData
import org.junit.jupiter.api.io.TempDir
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import java.util.logging.Logger
import javax.imageio.ImageIO
import kotlin.test.*

class RendererTest {
    @TempDir lateinit var dir: Path
    private val stone = Wire().apply {
        word(1); word(0); word(1); blob("minecraft:stone".toByteArray())
    }.toByteArray()
    private val zero = ByteArray(32)
    private val edge = Wire().apply { repeat(16) { word(15) } }.toByteArray()

    // One uncompressed section at the origin in an Anvil file.
    private fun DataOutputStream.tag(id: Int, name: String) { writeByte(id); writeUTF(name) }

    private fun fixture(version: Int = 4000, states: DataOutputStream.() -> Unit = {
        tag(9, "palette"); writeByte(10); writeInt(1)
        tag(8, "Name"); writeUTF("minecraft:stone"); writeByte(0)
    }): Path {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use {
            it.tag(10, "")
            it.tag(3, "DataVersion"); it.writeInt(version)
            it.tag(3, "xPos"); it.writeInt(0)
            it.tag(3, "zPos"); it.writeInt(0)
            it.tag(9, "sections"); it.writeByte(10); it.writeInt(1)
            it.tag(1, "Y"); it.writeByte(0)
            it.tag(10, "block_states")
            it.states()
            repeat(3) { _ -> it.writeByte(0) }
        }
        val mca = ByteBuffer.allocate(12288)
        mca.putInt(513).position(8192)
        mca.putInt(buffer.size() + 1).put(3).put(buffer.toByteArray())
        return Files.write(dir.resolve("r.0.0.mca"), mca.array())
    }

    @Test fun paper26PalettesMatchLiveSnapshots() = Native(dir).use { native ->
        val compact = fixture(5023) {
            tag(9, "palette"); writeByte(8); writeInt(1); writeUTF("minecraft:oak_log")
        }
        val full = native.region(compact, ByteArray(1024))
        val vertical = Wire().apply {
            word(1); word(0); word(1); blob("minecraft:oak_log[axis=y]".toByteArray())
        }.toByteArray()
        assertTrue(full.png.isNotEmpty())
        assertContentEquals(native.patch(byteArrayOf(), listOf(Patch(0, zero, vertical))).png, full.png)

        val mixed = fixture(5023) {
            tag(9, "palette"); writeByte(10); writeInt(2)
            tag(8, ""); writeUTF("minecraft:stone"); writeByte(0)
            tag(8, "id"); writeUTF("minecraft:oak_log")
            tag(10, "properties"); tag(8, "axis"); writeUTF("x"); writeShort(0)
            tag(12, "data"); writeInt(256)
            repeat(256) { writeLong(1) } // Each row starts with one horizontal log.
        }
        val live = Wire().apply {
            word(1); word(0); word(2)
            blob("minecraft:stone".toByteArray()); blob("minecraft:oak_log[axis=x]".toByteArray())
            repeat(4096) { word(if (it % 16 == 0) 1 else 0) }
        }.toByteArray()
        val region = native.region(mixed, ByteArray(1024))
        assertContentEquals(edge, region.edge(0))
        assertContentEquals(native.patch(byteArrayOf(), listOf(Patch(0, zero, live))).png, region.png)
    }

    @Test fun fullAndIncrementalMatch() = Native(dir).use { native ->
        val full = native.region(fixture(), ByteArray(1024))
        val patch = native.patch(byteArrayOf(), listOf(Patch(0, zero, stone)))
        assertContentEquals(edge, full.edge(0))
        assertContentEquals(full.edge(0), patch.edge(0))
        assertContentEquals(full.png, patch.png)
        val together = native.patch(byteArrayOf(), listOf(Patch(0, zero, stone), Patch(32, zero, stone)))
        val split = native.patch(patch.png, listOf(Patch(32, patch.edge(0), stone)))
        assertContentEquals(together.png, split.png)
        val img = ImageIO.read(together.png.inputStream())
        assertEquals(512, img.width)
        assertNotEquals(img.getRGB(0, 0), img.getRGB(0, 16))
        assertEquals(img.getRGB(0, 1), img.getRGB(0, 16))
        assertFails { native.patch(byteArrayOf(), listOf(Patch(0, zero, byteArrayOf(1)))) }
        assertTrue(native.patch(full.png, listOf(Patch(0, zero, byteArrayOf(0,0)))).png.isEmpty())
    }

    @Test fun mixedPaletteAtNegativeHeight() = Native(dir).use { native ->
        fun state(name: String): BlockData = Proxy.newProxyInstance(
            javaClass.classLoader, arrayOf(BlockData::class.java)
        ) { obj, method, args ->
            when (method.name) {
                "getAsString" -> name
                "hashCode" -> name.hashCode()
                "equals" -> obj === args!![0]
                else -> error(method.name)
            }
        } as BlockData
        val air = state("minecraft:air")
        val log = state("minecraft:oak_log[axis=y]")
        val snapshot = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(ChunkSnapshot::class.java)) { _, method, args ->
            when (method.name) {
                "isSectionEmpty" -> (args!![0] as Int) != 0
                "getBlockData" -> if (args!!.toList() == listOf(3, -61, 15)) log else air
                else -> error(method.name)
            }
        } as ChunkSnapshot
        val bytes = snapshotBytes(snapshot, -64, 320)
        val patch = native.patch(byteArrayOf(), listOf(Patch(0, zero, bytes)))
        val expected = Wire().apply { repeat(16) { word(if (it == 3) -61 else -64) } }.toByteArray()
        assertContentEquals(expected, patch.edge(0))
        val image = ImageIO.read(patch.png.inputStream())
        assertNotEquals(0, image.getRGB(3, 15))
        assertEquals(0, image.getRGB(15, 3))
    }

    private class MemoryStorage : Storage {
        var fail = false
        val files = mutableMapOf<String, ByteArray>()
        override fun get(key: String) = files[key]
        override fun publish(key: String, png: ByteArray) {
            check(!fail)
            if (png.isEmpty()) files.remove(key) else files[key] = png
        }
        override fun close() {}
    }

    @Test fun signedBoundaryAndRestart() {
        val north = ChunkPos(-1, -1)
        val south = north.south
        assertEquals(1023, north.index)
        assertEquals("16/-1/-1.png", north.region.parent.key)
        val db = dir.resolve("catlas.db")
        val storage = MemoryStorage()
        val cache = Cache(dir.resolve("cache"), storage, "tiles")
        val target = Target("world", dir, "tiles")
        val world = target.id
        State(db).use { state -> state.mark(world, north) }
        Native(dir).use { native ->
            fun renderer(state: State) = Renderer(target, state, native, cache, 16, {
                CompletableFuture.completedFuture(if (it == north || it == south) stone else null)
            }, Logger.getAnonymousLogger(), {})
            Executors.newSingleThreadExecutor().use { pool ->
                State(db).use { state ->
                    val renderer = renderer(state)
                    renderer.render()
                    assertContentEquals(edge, state.edge(world, north))
                    assertContentEquals(edge, state.edge(world, south))
                    assertTrue(state.dirty(world).isEmpty())
                    storage.fail = true
                    assertFails { renderer.publish(pool, 1) }
                    assertEquals(4, state.pending(world).size)
                }
                State(db).use { state ->
                    storage.fail = false
                    renderer(state).publish(pool, 1)
                    assertTrue(state.pending(world).isEmpty())
                    val image = ImageIO.read(storage.files.getValue("tiles/17/-1/0.png").inputStream())
                    assertEquals(image.getRGB(511, 1), image.getRGB(511, 0))
                    assertTrue("tiles/16/-1/-1.png" in storage.files)
                }
            }
        }
    }

    @Test fun diskJobsPreserveLiveChangesAndNewRevisions() {
        State(dir.resolve("state.db")).use { state ->
            val p = ChunkPos(0, 0)
            state.mark("w", p)
            state.saveEdges("w", mapOf(p to edge), true)
            assertEquals(listOf(p), state.dirty("w"))
            state.generated("w", p.region, 1, false)
            val previous = state.pending("w").single()
            state.generated("w", p.region, 2, true)
            state.uploaded("w", previous)
            assertEquals(2L, state.pending("w").single().revision)
            assertFails { state.transaction { state.saveEdges("w", mapOf(p to zero), false); error("rollback") } }
            assertContentEquals(edge, state.edge("w", p))
        }
    }
}
