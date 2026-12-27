package ngo.tsutori.catlas

import org.junit.jupiter.api.io.TempDir
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.FileTime
import java.util.concurrent.Executors
import java.util.logging.Logger
import javax.imageio.ImageIO
import kotlin.test.*

class RendererTest {
    @TempDir lateinit var dir: Path
    private val zero = ByteArray(32)
    private val edge = Wire().apply { repeat(16) { word(15) } }.toByteArray()
    private val origin = Tile(17, 0, 0)
    private val db get() = dir.resolve("catlas.db")
    private val target get() = Target("world", dir, "tiles")
    private val storage = MemoryStorage()
    private val cache get() = Cache(dir.resolve("cache"), storage, target.prefix, TileFormat.PNG)

    @Test fun gifPublicationAndRecovery() {
        val gif = Cache(dir.resolve("gif"), storage, "tiles", TileFormat.parse("gif"))
        val image = java.awt.image.BufferedImage(512, 512, java.awt.image.BufferedImage.TYPE_INT_ARGB)
        image.setRGB(1, 1, -1)
        val output = java.io.ByteArrayOutputStream()
        ImageIO.write(image, "png", output)
        val v = Version(origin, 1, 1, false)
        gif.stage(origin, 1, output.toByteArray())
        gif.publish(v)
        val key = "tiles/17/0/0.gif"
        assertEquals("GIF", storage.files.getValue(key).decodeToString(0, 3))
        gif.retire(v)
        val recovered = ImageIO.read(gif.read(origin, v).inputStream())
        assertEquals(0, recovered.getRGB(0, 0) ushr 24)
        assertEquals(-1, recovered.getRGB(1, 1))
        gif.publish(v.copy(empty = true))
        assertFalse(key in storage.files)
    }
    private val options = ScanOptions(settleSeconds = 0)

    private fun renderer(state: State, native: Native, opts: ScanOptions = options, minZoom: Int = 17) =
        Renderer(target, state, native, cache, minZoom, opts, Logger.getAnonymousLogger(), {})

    private fun DataOutputStream.tag(id: Int, name: String) { writeByte(id); writeUTF(name) }

    private fun chunk(version: Int = 4000, y: Int = 0, states: DataOutputStream.() -> Unit = {
        tag(9, "palette"); writeByte(10); writeInt(1)
        tag(8, "Name"); writeUTF("minecraft:stone"); writeByte(0)
    }): ByteArray {
        val buffer = ByteArrayOutputStream()
        DataOutputStream(buffer).use {
            it.tag(10, "")
            it.tag(3, "DataVersion"); it.writeInt(version)
            it.tag(3, "xPos"); it.writeInt(0)
            it.tag(3, "zPos"); it.writeInt(0)
            it.tag(9, "sections"); it.writeByte(10); it.writeInt(1)
            it.tag(1, "Y"); it.writeByte(y)
            it.tag(10, "block_states")
            it.states()
            repeat(3) { _ -> it.writeByte(0) }
        }
        return buffer.toByteArray()
    }

    private fun fixture(vararg entries: Pair<Int, ByteArray>, tile: Tile = origin,
                        timestamp: Int = 1, sector: Int = 2): Path {
        val mca = ByteBuffer.allocate((sector + entries.size) * 4096)
        entries.forEachIndexed { i, (index, nbt) ->
            mca.putInt(index * 4, (sector + i) * 256 + 1)
            mca.putInt(4096 + index * 4, timestamp)
            mca.position((sector + i) * 4096)
            mca.putInt(nbt.size + 1).put(3).put(nbt)
        }
        val path = Files.write(dir.resolve("r.${tile.x}.${tile.y}.mca"), mca.array())
        Files.setLastModifiedTime(path, FileTime.fromMillis(100000L + timestamp * 1000L))
        return path
    }

    @Test fun renamedGrassAcrossChunkVersions() = Native(dir).use { native ->
        fun grass(version: Int, name: String) = chunk(version) {
            tag(9, "palette"); writeByte(10); writeInt(1)
            tag(8, "Name"); writeUTF("minecraft:$name"); writeByte(0)
        }
        val file = fixture(0 to grass(3578, "grass"), 1 to grass(3698, "short_grass"))
        val full = native.region(file, ByteArray(1024))
        val patch = native.patch(file, byteArrayOf(), listOf(Patch(0, zero), Patch(1, zero)))
        assertContentEquals(full.png, patch.png)
        val image = ImageIO.read(full.png.inputStream())
        assertEquals(0xff007c00.toInt(), image.getRGB(0, 0))
        assertEquals(image.getRGB(0, 0), image.getRGB(16, 0))
        assertContentEquals(edge, patch.edge(0))
        assertContentEquals(edge, patch.edge(1))
    }

    @Test fun paper26PalettesMatchFullAndPatch() = Native(dir).use { native ->
        val compact = chunk(5023) {
            tag(9, "palette"); writeByte(8); writeInt(1); writeUTF("minecraft:oak_log")
        }
        val mixed = chunk(5023, -4) {
            tag(9, "palette"); writeByte(10); writeInt(2)
            tag(8, ""); writeUTF("minecraft:stone"); writeByte(0)
            tag(8, "id"); writeUTF("minecraft:oak_log")
            tag(10, "properties"); tag(8, "axis"); writeUTF("x"); writeShort(0)
            tag(12, "data"); writeInt(256)
            repeat(256) { writeLong(1) }
        }
        val file = fixture(0 to compact, 32 to mixed)
        val full = native.region(file, ByteArray(1024))
        val patch = native.patch(file, byteArrayOf(), listOf(Patch(0, zero), Patch(32, zero)))
        assertTrue(full.png.isNotEmpty())
        assertContentEquals(full.png, patch.png)
        assertContentEquals(edge, patch.edge(0))
        assertContentEquals(Wire().apply { repeat(16) { word(-49) } }.toByteArray(), patch.edge(1))
    }

    @Test fun headerChangesIncludeTimestampRollbackRelocationAndRemoval(): Unit = Native(dir).use { native ->
        val old = native.scan(fixture(1023 to chunk(), timestamp = -1), null)
        val timestamp = native.scan(fixture(1023 to chunk(), timestamp = 42), old.header)
        assertEquals(listOf(1023), timestamp.changed)
        val moved = native.scan(fixture(1023 to chunk(), timestamp = 42, sector = 3), timestamp.header)
        assertEquals(listOf(1023), moved.changed)
        val replaced = native.scan(fixture(0 to chunk()), moved.header)
        assertEquals(listOf(0, 1023), replaced.changed)
        assertTrue(native.scan(fixture(0 to chunk()), replaced.header).changed.isEmpty())
        assertFails { native.scan(Files.write(dir.resolve("partial"), ByteArray(128)), null) }
    }

    @Test fun finalSectorPaddingIsOptionalButChunkDataIsRequired() = Native(dir).use { native ->
        val nbt = chunk()
        val file = fixture(1023 to nbt)
        val padded = Files.readAllBytes(file)
        val header = native.scan(file, null).header
        val expected = native.region(file, ByteArray(1024))
        val end = 8192 + 4 + 1 + nbt.size
        for (length in listOf(end, end + 1)) {
            Files.write(file, padded.copyOf(length))
            assertTrue(native.scan(file, header).changed.isEmpty())
            val frame = native.region(file, ByteArray(1024))
            assertContentEquals(expected.png, frame.png)
            assertContentEquals(edge, frame.edge(1023))
        }
        Files.write(file, padded.copyOf(end - 1))
        val error = assertFailsWith<IllegalStateException> { native.scan(file, header) }
        assertContains(error.message.orEmpty(), "slot 1023")
        assertContains(error.message.orEmpty(), "declared=")
    }

    @Test fun incompleteLastWriteRetriesWithoutReplacingPublishedTile() = Native(dir).use { native ->
        State(db).use { state ->
            val renderer = renderer(state, native)
            fixture(31 to chunk())
            assertEquals(0, renderer.render())
            val baseline = state.header("world", origin)
            val original = state.current("world", origin)
            val nbt = chunk(y = -1)
            val file = fixture(31 to nbt, timestamp = 2)
            val unpadded = Files.readAllBytes(file).copyOf(8192 + 5 + nbt.size)
            Files.write(file, unpadded.copyOf(unpadded.size - 1))
            assertEquals(1, renderer.render(automatic = true))
            assertContentEquals(baseline, state.header("world", origin))
            assertEquals(original, state.current("world", origin))
            Files.write(file, unpadded)
            assertEquals(0, renderer.render(automatic = true))
            assertEquals(2L, state.current("world", origin)?.revision)
            assertContentEquals(native.scan(file, null).header, state.header("world", origin))
        }
    }

    @Test fun signedBoundaryAndRestart() {
        val north = ChunkPos(-1, -1)
        val south = north.south
        assertEquals(1023, north.index)
        assertEquals("16/-1/-1.png", north.region.parent.key)
        fixture(north.index to chunk(3465), tile = north.region) // Paper 1.20.1
        fixture(south.index to chunk(), tile = south.region)
        Native(dir).use { native ->
            val pool = Executors.newSingleThreadExecutor()
            try {
                State(db).use { state ->
                    val renderer = renderer(state, native, minZoom = 16)
                    assertEquals(0, renderer.render())
                    assertContentEquals(edge, state.edge("world", north))
                    assertContentEquals(edge, state.edge("world", south))
                    assertTrue(state.dirty("world").isEmpty())
                    storage.fail = true
                    assertFails { renderer.publish(pool, 1) }
                    assertEquals(4, state.pending("world").size)
                }
                State(db).use { state ->
                    storage.fail = false
                    val renderer = renderer(state, native, minZoom = 16)
                    renderer.publish(pool, 1)
                    assertTrue(state.pending("world").isEmpty())
                    val image = ImageIO.read(storage.files.getValue("tiles/17/-1/0.png").inputStream())
                    assertEquals(image.getRGB(511, 1), image.getRGB(511, 0))
                    assertTrue("tiles/16/-1/-1.png" in storage.files)
                    assertEquals(0, renderer.render(automatic = true))
                    assertTrue(state.pending("world").isEmpty())
                    fixture(tile = north.region, timestamp = 2)
                    assertEquals(0, renderer.render(automatic = true))
                    assertEquals(4, state.pending("world").size)
                    renderer.publish(pool, 1)
                    assertFalse("tiles/17/-1/-1.png" in storage.files)
                    val updated = ImageIO.read(storage.files.getValue("tiles/17/-1/0.png").inputStream())
                    assertNotEquals(updated.getRGB(511, 1), updated.getRGB(511, 0))
                }
            } finally {
                pool.shutdownNow()
            }
        }
    }

    @Test fun failedReadsRetryAndMatchFullRender() = Native(dir).use { native ->
        State(db).use { state ->
            val renderer = renderer(state, native)
            val file = fixture(0 to chunk(), 32 to chunk())
            assertEquals(0, renderer.render())
            val baseline = state.header("world", origin)
            fixture(0 to byteArrayOf(1), 32 to chunk(), timestamp = 2)
            assertEquals(1, renderer.render(automatic = true))
            assertContentEquals(baseline, state.header("world", origin))
            fixture(0 to chunk(y = 1), 32 to chunk(), timestamp = 2)
            assertEquals(0, renderer.render(automatic = true))
            val latest = state.current("world", origin)!!
            assertEquals(2L, latest.revision)
            assertContentEquals(native.region(file, ByteArray(1024)).png, cache.read(origin, latest))
            assertTrue(state.dirty("world").isEmpty())
        }
    }

    @Test fun scanControlsAndSameSecondWrites() = Native(dir).use { native ->
        State(db).use { state ->
            val file = fixture(0 to chunk())
            fixture(0 to chunk(), tile = Tile(17, 1, 0))
            Files.setLastModifiedTime(file, FileTime.fromMillis(System.currentTimeMillis()))
            renderer(state, native, ScanOptions(settleSeconds = 60)).render(automatic = true)
            assertNull(state.header("world", origin))
            assertEquals(1, state.stamps("world").size)
            val limited = renderer(state, native, options.copy(maxRegions = 1))
            limited.render(automatic = true)
            assertEquals(2, state.stamps("world").size)
            val initial = state.current("world", origin)!!
            val stamp = Files.getLastModifiedTime(file)
            fixture(0 to chunk(y = 1), timestamp = 2)
            Files.setLastModifiedTime(file, stamp)
            limited.render(automatic = true)
            assertEquals(initial, state.current("world", origin))
            renderer(state, native, options.copy(verifyHeaders = true)).render(automatic = true)
            // The height changed, but a uniform stone surface still has identical pixels.
            assertContentEquals(Wire().apply { repeat(16) { word(31) } }.toByteArray(),
                state.edge("world", origin.chunk(0)))
            assertEquals(initial, state.current("world", origin))
            fixture(0 to chunk(y = 2), timestamp = 2)
            renderer(state, native, options.copy(redrawOnIdenticalHeader = true)).render(automatic = true)
            assertEquals(2L, state.current("world", origin)?.revision)
            assertContentEquals(Wire().apply { repeat(16) { word(47) } }.toByteArray(),
                state.edge("world", origin.chunk(0)))
        }
    }

    @Test fun limitedScanContinuesPastBusyRegions() = Native(dir).use { native ->
        State(db).use { state ->
            val other = Tile(17, 1, 0)
            fixture(0 to chunk())
            fixture(0 to chunk(), tile = other)
            val limited = renderer(state, native, options.copy(maxRegions = 1))
            assertEquals(0, limited.render(automatic = true))
            assertEquals(setOf(origin), state.stamps("world").keys)
            fixture(0 to chunk(y = 1), timestamp = 2)
            assertEquals(0, limited.render(automatic = true))
            assertEquals(setOf(origin, other), state.stamps("world").keys)
            assertContentEquals(edge, state.edge("world", origin.chunk(0)))
            assertEquals(0, limited.render(automatic = true))
            assertFalse(edge.contentEquals(state.edge("world", origin.chunk(0))))
        }
    }

    @Test fun incrementalReadSkipsUnrelatedChunks() = Native(dir).use { native ->
        State(db).use { state ->
            val renderer = renderer(state, native)
            fixture(0 to chunk(), 31 to chunk())
            assertEquals(0, renderer.render())
            // Only slot 0 receives a new timestamp. Slot 31 would fail if decoded.
            val file = fixture(0 to chunk(y = -1), 31 to byteArrayOf(1))
            val bytes = Files.readAllBytes(file)
            ByteBuffer.wrap(bytes).putInt(4096, 2)
            Files.write(file, bytes)
            assertEquals(0, renderer.render(automatic = true))
            assertContentEquals(edge, state.edge("world", origin.chunk(31)))
            assertFalse(edge.contentEquals(state.edge("world", origin.chunk(0))))
            assertEquals(1, renderer.render(full = true))
        }
    }

    @Test fun diskJobsPreserveNewRevisions() {
        State(db).use { state ->
            val p = ChunkPos(0, 0)
            state.mark("w", p)
            state.saveEdges("w", mapOf(p to edge))
            assertTrue(state.dirty("w").isEmpty())
            state.generated("w", p.region, 1, false)
            val previous = state.pending("w").single()
            state.generated("w", p.region, 2, true)
            state.uploaded("w", previous)
            assertEquals(2L, state.pending("w").single().revision)
            assertFails { state.transaction { state.saveEdges("w", mapOf(p to zero)); error("rollback") } }
            assertContentEquals(edge, state.edge("w", p))
        }
    }

    private class MemoryStorage : Storage {
        var fail = false
        val files = mutableMapOf<String, ByteArray>()
        override fun get(key: String) = files[key]
        override fun publish(key: String, bytes: ByteArray) {
            check(!fail)
            if (bytes.isEmpty()) files.remove(key) else files[key] = bytes
        }
        override fun close() {}
    }
}
