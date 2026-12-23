package ngo.tsutori.catlas

import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutorService
import java.util.logging.Logger

internal data class Target(val id: String, val folder: Path, val prefix: String)
internal typealias Snapshot = (ChunkPos) -> CompletableFuture<ByteArray?>

internal class Renderer(
    private val target: Target,
    private val state: State,
    private val native: Native,
    private val cache: Cache,
    private val minZoom: Int,
    private val snapshot: Snapshot,
    private val log: Logger,
    private val checkpoint: (String) -> Unit,
    private val flushChanges: () -> Unit = {},
) {
    private val world = target.id
    private fun path(t: Tile) = target.folder.resolve("r.${t.x}.${t.y}.mca")
    private val regionPattern = Regex("""r\.(-?\d+)\.(-?\d+)\.mca""")

    fun scheduleFull() {
        val regions = Files.list(target.folder).use { files ->
            files.map { regionPattern.matchEntire(it.fileName.toString()) }
                .filter { it != null }
                .map { Tile(17, it!!.groupValues[1].toInt(), it.groupValues[2].toInt()) }
                .toList()
        }
        state.transaction { regions.forEach { state.enqueue(world, it) } }
    }

    private fun save(tile: Tile, bytes: ByteArray, edges: Map<ChunkPos, ByteArray> = emptyMap(),
                     full: Boolean = false, south: Set<ChunkPos> = emptySet()) {
        val old = state.current(world, tile)
        val revision = (old?.revision ?: 0) + 1
        cache.stage(tile, revision, bytes)
        state.transaction {
            state.generated(world, tile, revision, bytes.isEmpty())
            if (edges.isNotEmpty()) state.saveEdges(world, edges, full)
            south.forEach { state.mark(world, it) }
            if (full || tile.zoom < 17) state.finish(world, tile)
            if (tile.zoom > minZoom) state.enqueue(world, tile.parent)
        }
        if (old != null) cache.retire(old)
    }

    private fun full(tile: Tile) {
        val file = path(tile)
        val north = ByteArray(1024)
        if (Files.exists(path(tile.copy(y = tile.y - 1)))) {
            for (i in 0..31) {
                val p = tile.chunk(i).north
                northEdge(p).copyInto(north, i * 32)
            }
        }
        val modified = Files.getLastModifiedTime(file)
        val frame = native.region(file, north)
        check(modified == Files.getLastModifiedTime(file)) { "Region changed during render: $file" }
        val edges = (0..1023).associate { tile.chunk(it) to frame.edge(it) }
        save(tile, frame.png, edges, full = true)
    }

    private fun northEdge(p: ChunkPos): ByteArray {
        state.edge(world, p)?.let { return it }
        val data = snapshot(p).get()
        // The CLI seeds a missing northern region with zero and missing chunks with Y_BOTTOM.
        if (data == null && p.index >= 992 && !Files.exists(path(p.region))) return ByteArray(32)
        val edge = native.patch(byteArrayOf(), listOf(Patch(p.index, ByteArray(32), data ?: EMPTY))).edge(0)
        state.saveEdges(world, mapOf(p to edge), full = true)
        return edge
    }

    private fun patch(tile: Tile, positions: List<ChunkPos>) {
        val old = state.current(world, tile)
        val png = cache.read(tile, old)
        val futures = positions.associateWith(snapshot)
        val changes = positions.map { p ->
            // The native batch carries southern edges forward between adjacent rows.
            val north = if (p.north in futures) ByteArray(32) else northEdge(p.north)
            Patch(p.index, north, futures.getValue(p).get() ?: EMPTY)
        }
        val frame = native.patch(png, changes)
        val edges = positions.mapIndexed { i, p -> p to frame.edge(i) }.toMap()
        val south = mutableSetOf<ChunkPos>()
        for ((p, edge) in edges) {
            val previous = state.edge(world, p)
            val wasPresent = previous != null && !previous.contentEquals(EMPTY_EDGE)
            if (p.south !in edges && !edge.contentEquals(previous) &&
                (wasPresent || futures.getValue(p).get() != null)) {
                south.add(p.south)
            }
        }
        save(tile, frame.png, edges, south = south)
    }

    fun render(): Int {
        // Keep unsuccessful jobs durable without starving unrelated regions.
        var failures = 0
        fun attempt(tile: Tile, action: () -> Unit) {
            try {
                action()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                failures++
                log.warning("Deferring ${tile.key}: ${e.message}")
            }
        }
        val jobs = state.jobs(world, 17)
        for ((index, tile) in jobs.withIndex()) {
            flushChanges()
            checkpoint("region ${index+1}/${jobs.size} $tile")
            attempt(tile) { full(tile) }
        }
        // An edge change can schedule a southern neighbour in another region.
        while (true) {
            val dirty = state.dirty(world)
            if (dirty.isEmpty()) break
            for ((tile, list) in dirty.groupBy { it.region }) {
                for (batch in list.chunked(16)) {
                    checkpoint("patch $tile (${batch.size} chunks)")
                    attempt(tile) { patch(tile, batch) }
                }
            }
            if (failures > 0) break
        }
        for (zoom in 16 downTo minZoom) {
            for (tile in state.jobs(world, zoom)) {
                flushChanges()
                checkpoint("parent $tile")
                attempt(tile) {
                    val children = tile.children().map { cache.read(it, state.current(world, it)) }
                    save(tile, native.parent(children))
                }
            }
        }
        return failures
    }

    fun publish(pool: ExecutorService, concurrency: Int) {
        val pending = state.pending(world)
        var failures = 0
        for ((index, batch) in pending.chunked(concurrency).withIndex()) {
            flushChanges()
            checkpoint("upload ${index * concurrency}/${pending.size}")
            val results = batch.associateWith { v -> pool.submit<Unit> { cache.publish(v) } }
            for ((v, result) in results) {
                try {
                    result.get()
                    state.uploaded(world, v)
                } catch (e: java.util.concurrent.ExecutionException) {
                    failures++
                    log.warning("Upload failed for ${v.tile.key}: ${e.cause?.message}")
                }
            }
        }
        check(failures == 0) { "$failures pending uploads will be retried" }
    }

    private companion object {
        val EMPTY = byteArrayOf(0, 0)
        val EMPTY_EDGE = Wire().apply { repeat(16) { word(-64) } }.toByteArray()
    }
}
