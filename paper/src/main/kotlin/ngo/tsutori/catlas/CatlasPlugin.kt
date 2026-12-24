package ngo.tsutori.catlas

import org.bukkit.command.Command
import org.bukkit.command.CommandSender
import org.bukkit.plugin.java.JavaPlugin
import java.util.concurrent.*
import java.util.concurrent.atomic.AtomicBoolean
import java.util.logging.Level

class CatlasPlugin : JavaPlugin() {
    private var engine: Engine? = null

    override fun onEnable() {
        saveDefaultConfig()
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
}

private class Engine(private val plugin: CatlasPlugin, val worlds: Map<String, Target>) : AutoCloseable {
    private val config = plugin.config
    private val root = plugin.dataFolder.toPath()
    private val format = TileFormat.parse(config.getString("render.format", "gif")!!)
    private val minZoom = config.getInt("render.min-zoom", 8).also { require(it in 0..17) }
    private val incremental = config.getConfigurationSection("render.incremental")
    private val interval = (incremental?.getLong("interval-seconds", 300) ?: 300L).also {
        require(it > 0) { "interval-seconds must be positive" }
    }
    private val automatic = incremental?.getBoolean("enabled", true) ?: true
    private val scanOnStartup = incremental?.getBoolean("scan-on-startup", true) ?: true
    private val options = ScanOptions(
        settleSeconds = incremental?.getLong("settle-seconds", 2) ?: 2L,
        maxRegions = incremental?.getInt("max-regions-per-run", 32) ?: 32,
        fullThreshold = incremental?.getInt("full-render-threshold", 256) ?: 256,
        verifyHeaders = incremental?.getBoolean("verify-headers", false) ?: false,
        redrawOnIdenticalHeader = incremental?.getBoolean("redraw-on-identical-header", false) ?: false,
    )
    private val concurrency = config.getInt("storage.upload-concurrency", 4).also { require(it in 1..32) }
    private val uploads = Executors.newFixedThreadPool(concurrency)
    private val coordinator = Executors.newSingleThreadScheduledExecutor()
    private val running = AtomicBoolean()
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

    private val renderers = worlds.mapValues { (key, target) ->
        // Keep the original PNG revisions and track GIF uploads independently.
        val id = if (format == TileFormat.PNG) target.id else "${target.id}-gif"
        Renderer(target.copy(id = id), state, native, Cache(root.resolve("cache/$id"), storage, target.prefix, format),
            minZoom, options, plugin.logger) { step ->
            if (cancelled || stopping) throw CancellationException()
            status = "$key: $step"
        }
    }

    private val configured = mutableSetOf<String>()

    fun start() {
        val full = config.getBoolean("render.full-render-on-startup")
        submit(null, full, uploadsOnly = !full && !(automatic && scanOnStartup))
        coordinator.scheduleWithFixedDelay({
            if (!stopping) submit(null, false, uploadsOnly = !automatic)
        }, interval, interval, TimeUnit.SECONDS)
    }

    fun submit(name: String?, full: Boolean, uploadsOnly: Boolean = false): Boolean {
        if (stopping || !running.compareAndSet(false, true)) return false
        cancelled = false
        coordinator.execute {
            try {
                var error: String? = null
                for ((key, renderer) in renderers) {
                    if (name != null && name != key) continue
                    try {
                        val deferred = if (uploadsOnly) 0 else renderer.render(full, automatic = name == null && !full)
                        renderer.publish(uploads, concurrency)
                        if (deferred == 0 && key !in configured && !cancelled && !stopping) {
                            storage.publish("${worlds.getValue(key).prefix}/world.json", format.config(minZoom).toByteArray())
                            configured.add(key)
                        }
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
    }

    override fun close() {
        stopping = true
        cancel()
        coordinator.execute {
            uploads.shutdown()
            storage.close()
            native.close()
            state.close()
        }
        coordinator.shutdown()
        if (!coordinator.awaitTermination(5, TimeUnit.SECONDS)) plugin.logger.warning("Catlas is finishing background work")
    }
}
