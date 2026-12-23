package ngo.tsutori.catlas

import org.bukkit.World
import org.bukkit.block.Block
import org.bukkit.command.Command
import org.bukkit.command.CommandSender
import org.bukkit.event.*
import org.bukkit.event.block.*
import org.bukkit.event.entity.EntityChangeBlockEvent
import org.bukkit.event.entity.EntityExplodeEvent
import org.bukkit.event.world.ChunkLoadEvent
import org.bukkit.event.world.StructureGrowEvent
import org.bukkit.plugin.java.JavaPlugin
import java.util.concurrent.*
import java.util.concurrent.atomic.AtomicBoolean
import java.util.logging.Level

class CatlasPlugin : JavaPlugin(), Listener {
    private var engine: Engine? = null

    override fun onEnable() {
        saveDefaultConfig()
        server.pluginManager.registerEvents(this, this)
        start()
    }

    private fun start() {
        try {
            val worlds = config.getConfigurationSection("worlds")!!.getKeys(false)
                .filter { config.getBoolean("worlds.$it.enabled") }
                .associateWith { name ->
                    val w = requireNotNull(server.getWorld(name)) { "World not loaded: $name" }
                    val prefix = config.getString("worlds.$name.prefix")!!.trim('/')
                    require(prefix.isNotBlank()) { "Empty prefix for $name" }
                    Target(w.uid.toString(), w.worldPath.resolve("region"), prefix)
                }
            require(worlds.isNotEmpty() && worlds.values.map { it.prefix }.distinct().size == worlds.size) {
                "Configure enabled worlds with unique prefixes"
            }
            require(!config.getString("storage.bucket").isNullOrBlank()) { "Set storage.bucket in config.yml" }
            engine = Engine(this, worlds).also { it.start() }
        } catch (e: Exception) {
            logger.log(Level.SEVERE, "Catlas inactive. Correct configuration and run /catlas reload", e)
        }
    }

    override fun onDisable() {
        engine?.close()
        engine = null
    }

    override fun onCommand(sender: CommandSender, command: Command, label: String, args: Array<out String>): Boolean {
        val current = engine
        val op = args.firstOrNull()
        val response = when {
            op == "reload" -> {
                if (current?.busy == true) "Cancel the current job before reloading."
                else {
                    current?.close()
                    engine = null
                    reloadConfig()
                    start()
                    if (engine != null) "Catlas reloaded." else "Catlas inactive. Check the server log."
                }
            }
            current == null -> "Catlas inactive. Check config.yml and run /catlas reload."
            op == "status" -> current.status
            op == "cancel" -> { current.cancel(); "Cancellation requested." }
            op == "render" || op == "update" -> {
                val name = args.getOrNull(1) ?: return false
                if (name !in current.worlds) "World not enabled: $name"
                else if (current.submit(name, op == "render")) "Catlas $op queued for $name."
                else "Catlas is busy. Use /catlas status."
            }
            else -> return false
        }
        sender.sendMessage(response)
        return true
    }

    private fun changed(b: Block) = mark(b.world, b.x shr 4, b.z shr 4)
    private fun mark(w: World, x: Int, z: Int) {
        engine?.mark(w.name, ChunkPos(x, z))
    }

    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun place(e: BlockPlaceEvent) {
        changed(e.block)
        if (e is BlockMultiPlaceEvent) e.replacedBlockStates.forEach { changed(it.block) }
    }
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun remove(e: BlockBreakEvent) = changed(e.block)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun explode(e: EntityExplodeEvent) = e.blockList().forEach(::changed)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun blast(e: BlockExplodeEvent) = e.blockList().forEach(::changed)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun entity(e: EntityChangeBlockEvent) = changed(e.block)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun flow(e: BlockFromToEvent) = changed(e.toBlock)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun grow(e: BlockGrowEvent) = changed(e.block)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun tree(e: StructureGrowEvent) = e.blocks.forEach { changed(it.block) }
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun fade(e: BlockFadeEvent) = changed(e.block)
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun extend(e: BlockPistonExtendEvent) = e.blocks.forEach { changed(it); changed(it.getRelative(e.direction)) }
    @EventHandler(priority = EventPriority.MONITOR, ignoreCancelled = true)
    fun retract(e: BlockPistonRetractEvent) = e.blocks.forEach { changed(it); changed(it.getRelative(e.direction)) }
    @EventHandler(priority = EventPriority.MONITOR)
    fun generated(e: ChunkLoadEvent) {
        if (e.isNewChunk) mark(e.world, e.chunk.x, e.chunk.z)
    }
}

private class Engine(private val plugin: CatlasPlugin, val worlds: Map<String, Target>) : AutoCloseable {
    private val config = plugin.config
    private val root = plugin.dataFolder.toPath()
    private val minZoom = config.getInt("render.min-zoom", 8).also { require(it in 0..17) }
    private val interval = config.getLong("render.incremental.interval-seconds", 30).also { require(it > 0) }
    private val automatic = config.getBoolean("render.incremental.enabled")
    private val concurrency = config.getInt("storage.upload-concurrency", 4).also { require(it in 1..32) }
    private val workers = Executors.newFixedThreadPool(config.getInt("render.workers", 2).also { require(it in 1..32) })
    private val uploads = Executors.newFixedThreadPool(concurrency)
    private val coordinator = Executors.newSingleThreadScheduledExecutor()
    private val pending = worlds.mapValues { ConcurrentHashMap.newKeySet<ChunkPos>() }
    private val running = AtomicBoolean()
    private val waiting = ConcurrentHashMap.newKeySet<CompletableFuture<ByteArray?>>()
    @Volatile private var stopping = false
    @Volatile private var cancelled = false
    @Volatile var status = "Starting"
    val busy get() = running.get()

    private val state = State(root.resolve("catlas.db"))
    private val native = try {
        Native(root.resolve("natives"))
    } catch (e: Throwable) {
        state.close()
        throw e
    }
    private val storage = try {
        S3(config.getString("storage.endpoint", "")!!, config.getString("storage.region")!!,
            config.getString("storage.bucket")!!, config.getBoolean("storage.path-style"))
    } catch (e: Throwable) {
        native.close()
        state.close()
        throw e
    }

    fun start() {
        val full = config.getBoolean("render.full-render-on-startup")
        submit(null, full, uploadsOnly = !automatic && !full)
        coordinator.scheduleWithFixedDelay({
            if (!stopping) runCatching { flush() }.onFailure { plugin.logger.log(Level.SEVERE, "Dirty queue failed", it) }
        }, 1, 1, TimeUnit.SECONDS)
        coordinator.scheduleWithFixedDelay({
            if (!stopping) submit(null, false, uploadsOnly = !automatic)
        }, interval, interval, TimeUnit.SECONDS)
    }

    fun mark(world: String, pos: ChunkPos) { pending[world]?.add(pos) }

    private fun flush() {
        for ((name, queue) in pending) {
            if (queue.isEmpty()) continue
            val batch = queue.toList().filter { queue.remove(it) }
            try {
                state.transaction { batch.forEach { state.mark(worlds.getValue(name).id, it) } }
            } catch (e: Exception) {
                queue.addAll(batch)
                throw e
            }
        }
    }

    // Only Paper's primary thread touches the world. Never wait for a chunk on that thread.
    private fun snapshot(name: String, p: ChunkPos): CompletableFuture<ByteArray?> {
        val result = CompletableFuture<ByteArray?>()
        waiting.add(result)
        result.orTimeout(60, TimeUnit.SECONDS).whenComplete { _, _ -> waiting.remove(result) }
        if (stopping || cancelled) result.cancel(false)
        else plugin.server.scheduler.runTask(plugin, Runnable {
            if (result.isDone) return@Runnable
            try {
                val w = checkNotNull(plugin.server.getWorld(name))
                check(w.uid.toString() == worlds.getValue(name).id)
                val min = w.minHeight
                val max = w.maxHeight
                w.getChunkAtAsync(p.x, p.z, false).thenApply { chunk ->
                    chunk?.getChunkSnapshot(true, false, false, false)
                }.thenApplyAsync({ snap -> snap?.let { snapshotBytes(it, min, max) } }, workers)
                    .whenComplete { bytes, e ->
                        if (e != null) result.completeExceptionally(e) else result.complete(bytes)
                    }
            } catch (e: Exception) { result.completeExceptionally(e) }
        })
        return result
    }

    fun submit(name: String?, full: Boolean, uploadsOnly: Boolean = false): Boolean {
        if (stopping || !running.compareAndSet(false, true)) return false
        cancelled = false
        coordinator.execute {
            try {
                flush()
                var error: String? = null
                for ((key, target) in worlds) {
                    if (name != null && name != key) continue
                    val renderer = Renderer(target, state, native, Cache(root.resolve("cache/${target.id}"), storage, target.prefix),
                        minZoom, { snapshot(key, it) }, plugin.logger,
                        checkpoint = { step ->
                            if (cancelled || stopping) throw CancellationException()
                            status = "$key: $step"
                        },
                        flushChanges = ::flush
                    )
                    try {
                        if (full) renderer.scheduleFull()
                        val deferred = if (uploadsOnly) 0 else renderer.render()
                        renderer.publish(uploads, concurrency)
                        if (deferred > 0) {
                            // Renderer already logged each failed tile. Keep the retry status
                            // without manufacturing an exception on every scheduled pass.
                            error = "$key: $deferred render operations deferred"
                        } else if (name != null) {
                            plugin.logger.info("Finished Catlas job for $key")
                        }
                    } catch (e: CancellationException) { throw e }
                    catch (e: Exception) {
                        error = "$key: ${e.message}"
                        plugin.logger.log(Level.WARNING, error, e)
                    }
                }
                status = error ?: "Idle"
            } catch (_: CancellationException) {
                if (!stopping) {
                    worlds.filterKeys { name == null || it == name }.values.forEach { state.cancelFull(it.id) }
                }
                status = "Cancelled"
            } catch (e: Exception) {
                status = "Failed: ${e.message}"
                plugin.logger.log(Level.SEVERE, status, e)
            } finally {
                running.set(false)
            }
        }
        return true
    }

    fun cancel() {
        cancelled = true
        waiting.forEach { it.cancel(false) }
    }

    override fun close() {
        stopping = true
        cancel()
        coordinator.execute {
            try { flush() } finally {
                workers.shutdownNow()
                uploads.shutdown()
                storage.close()
                native.close()
                state.close()
            }
        }
        coordinator.shutdown()
        if (!coordinator.awaitTermination(5, TimeUnit.SECONDS)) plugin.logger.warning("Catlas is finishing background work")
    }
}
