package ngo.tsutori.catlas

import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.attribute.BasicFileAttributes
import java.util.concurrent.CancellationException
import java.util.concurrent.ExecutorService
import java.util.concurrent.TimeUnit
import java.util.logging.Logger

internal data class Target(val id: String, val folder: Path, val prefix: String)
internal data class ScanOptions(
    val settleSeconds: Long = 2,
    val maxRegions: Int = 32,
    val fullThreshold: Int = 256,
    val verifyHeaders: Boolean = false,
    val redrawOnIdenticalHeader: Boolean = false,
) {
    init {
        require(settleSeconds >= 0) { "settle-seconds must be non-negative" }
        require(maxRegions >= 0) { "max-regions-per-run must be non-negative" }
        require(fullThreshold in 1..1024) { "full-render-threshold must be 1..1024" }
    }
}

internal class Renderer(
    private val target: Target,
    private val state: State,
    private val native: Native,
    private val cache: Cache,
    private val minZoom: Int,
    private val options: ScanOptions,
    private val log: Logger,
    private val checkpoint: (String) -> Unit,
) {
    private val world = target.id
    private var nextRegion = 0
    private fun path(t: Tile) = target.folder.resolve("r.${t.x}.${t.y}.mca")
    private val regionPattern = Regex("""r\.(-?\d+)\.(-?\d+)\.mca""")

    private fun regions() = Files.list(target.folder).use { paths ->
        paths.iterator().asSequence().mapNotNull { path ->
            val match = regionPattern.matchEntire(path.fileName.toString()) ?: return@mapNotNull null
            Tile(17, match.groupValues[1].toInt(), match.groupValues[2].toInt())
        }.sortedWith(compareBy(Tile::x, Tile::y)).toList()
    }

    private fun stamp(file: Path): FileStamp {
        val attrs = Files.readAttributes(file, BasicFileAttributes::class.java)
        return FileStamp(attrs.lastModifiedTime().to(TimeUnit.NANOSECONDS), attrs.size())
    }

    private fun save(tile: Tile, bytes: ByteArray?, commit: () -> Unit = {}) {
        val old = state.current(world, tile)
        val revision = (old?.revision ?: 0) + 1
        if (bytes != null) cache.stage(tile, revision, bytes)
        state.transaction {
            commit()
            state.finish(world, tile)
            if (bytes != null) {
                state.generated(world, tile, revision, bytes.isEmpty())
                if (tile.zoom > minZoom) state.enqueue(world, tile.parent)
            }
        }
        if (bytes != null && old != null) cache.retire(old)
    }

    // Match the CLI's zero seed at a missing northern region. If the neighbour
    // has no baseline yet, read its last row directly without loading it in Paper.
    private fun northRow(tile: Tile): ByteArray {
        val above = tile.copy(y = tile.y - 1)
        val file = path(above)
        val row = ByteArray(1024)
        if (Files.notExists(file)) return row
        val missing = mutableListOf<Patch>()
        for (i in 0..31) {
            val index = 992 + i
            val edge = state.edge(world, above.chunk(index))
            if (edge != null) edge.copyInto(row, i * 32)
            else missing.add(Patch(index, ByteArray(32)))
        }
        if (missing.isNotEmpty()) {
            val before = stamp(file)
            val frame = native.patch(file, byteArrayOf(), missing)
            check(stamp(file) == before) { "Northern region changed during read: $file" }
            missing.forEachIndexed { i, patch -> frame.edge(i).copyInto(row, (patch.index - 992) * 32) }
        }
        return row
    }

    private fun updateRegion(
        tile: Tile, before: FileStamp, stampChanged: Boolean, force: Boolean, dirty: Set<Int>,
    ): Set<ChunkPos>? {
        val file = path(tile)
        val previous = state.header(world, tile)
        val diff = native.scan(file, previous)
        val old = state.current(world, tile)
        val changed = (diff.changed + dirty).toSet()
        val full = force || previous == null || old == null || changed.size >= options.fullThreshold ||
            (stampChanged && options.redrawOnIdenticalHeader && diff.changed.isEmpty())
        if (!full && changed.isEmpty()) {
            check(before == stamp(file)) { "Region changed during scan: $file" }
            if (stampChanged || !diff.header.contentEquals(previous)) {
                state.saveHeader(world, tile, before, diff.header)
            }
            return null
        }

        // One PNG encode per region. A changed column can shade the first row
        // immediately to its south, including across region boundaries.
        val indices = if (full) (0..1023).toList() else
            (changed + changed.filter { it < 992 }.map { it + 32 }).sorted()
        val north by lazy { northRow(tile) }
        val base = if (full) null else cache.read(tile, old)
        val frame = if (base == null) {
            native.region(file, north)
        } else {
            val patches = indices.map { i ->
                val edge = when {
                    i < 32 -> north.copyOfRange(i * 32, i * 32 + 32)
                    i - 32 in changed -> ByteArray(32) // Rust carries the new edge forward.
                    else -> checkNotNull(state.edge(world, tile.chunk(i - 32))) {
                        "Missing edge in $tile. Run /catlas render."
                    }
                }
                Patch(i, edge)
            }
            native.patch(file, base, patches)
        }
        check(before == stamp(file)) { "Region changed during render: $file" }
        val edges = indices.mapIndexed { i, index -> tile.chunk(index) to frame.edge(i) }.toMap()
        val south = mutableSetOf<ChunkPos>()
        if (Files.exists(path(tile.copy(y = tile.y + 1)))) {
            for ((pos, edge) in edges) {
                if (pos.index >= 992 && !edge.contentEquals(state.edge(world, pos))) south.add(pos.south)
            }
        }
        save(tile, frame.png.takeUnless { it.contentEquals(base) }) {
            state.saveEdges(world, edges)
            state.saveHeader(world, tile, before, diff.header)
            south.forEach { state.mark(world, it) }
        }
        return south
    }

    fun render(full: Boolean = false, automatic: Boolean = false): Int {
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

        val files = regions()
        if (full) state.transaction { files.forEach { state.enqueue(world, it) } }
        val queued = state.jobs(world, 17).toSet()
        val stamps = state.stamps(world)
        val dirty = mutableMapOf<Tile, MutableSet<Int>>()
        fun mark(p: ChunkPos) { dirty.getOrPut(p.region) { mutableSetOf() }.add(p.index) }
        state.dirty(world).forEach(::mark)
        var updated = 0
        // Resume after the previous batch so busy regions cannot starve later ones.
        val start = if (automatic) nextRegion else 0
        nextRegion = 0
        for (index in files.indices) {
            val position = (start + index) % files.size
            if (automatic && options.maxRegions > 0 && updated >= options.maxRegions) {
                nextRegion = position
                break
            }
            val tile = files[position]
            checkpoint("scan ${index + 1}/${files.size} $tile")
            attempt(tile) {
                val before = stamp(path(tile))
                val changed = before != stamps[tile]
                if (automatic && !options.verifyHeaders && !changed && tile !in queued && tile !in dirty) {
                    return@attempt
                }
                val age = System.currentTimeMillis() - TimeUnit.NANOSECONDS.toMillis(before.modifiedNs)
                if (automatic && age < TimeUnit.SECONDS.toMillis(options.settleSeconds)) return@attempt
                updated++
                val neighbours = updateRegion(tile, before, changed, tile in queued, dirty[tile].orEmpty())
                if (neighbours == null) updated-- else neighbours.forEach(::mark)
            }
        }
        for (zoom in 16 downTo minZoom) {
            for (tile in state.jobs(world, zoom)) {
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
}
