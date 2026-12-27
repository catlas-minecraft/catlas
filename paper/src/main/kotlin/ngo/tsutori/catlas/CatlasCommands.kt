package ngo.tsutori.catlas

import com.mojang.brigadier.CommandDispatcher
import com.mojang.brigadier.arguments.StringArgumentType
import com.mojang.brigadier.builder.LiteralArgumentBuilder.literal
import com.mojang.brigadier.builder.RequiredArgumentBuilder.argument
import com.mojang.brigadier.exceptions.CommandSyntaxException
import org.bukkit.command.Command
import org.bukkit.command.CommandSender
import org.bukkit.command.TabExecutor

private typealias Reply = (String) -> Unit

internal interface RenderControl {
    val worldNames: Set<String>
    val status: String
    fun queue(world: String, full: Boolean): Boolean
    fun cancel()
}

internal class CatlasCommands(
    private val engine: () -> RenderControl?,
    reload: () -> String,
) : TabExecutor {
    private val dispatcher = CommandDispatcher<Reply>()

    init {
        registerRender("render", full = true)
        registerRender("update", full = false)
        register("status") { withEngine { it.status } }
        register("cancel") {
            withEngine {
                it.cancel()
                "Cancellation requested."
            }
        }
        register("reload", reload)
    }

    private fun register(name: String, action: () -> String) {
        dispatcher.register(literal<Reply>(name).executes { context ->
            context.source(action())
            1
        })
    }

    private fun registerRender(operation: String, full: Boolean) {
        val world = argument<Reply, String>("world", StringArgumentType.greedyString())
            .suggests { _, builder ->
                engine()?.worldNames.orEmpty()
                    .filter { it.startsWith(builder.remaining) }
                    .forEach { builder.suggest(it) }
                builder.buildFuture()
            }
            .executes { context ->
                val name = StringArgumentType.getString(context, "world")
                context.source(queue(operation, name, full))
                1
            }
        dispatcher.register(literal<Reply>(operation).then(world))
    }

    private fun queue(operation: String, name: String, full: Boolean) = withEngine { current ->
        when {
            name !in current.worldNames -> "World not enabled: $name"
            current.queue(name, full) -> "Catlas $operation queued for $name."
            else -> "Catlas is busy. Use /catlas status."
        }
    }

    private fun withEngine(action: (RenderControl) -> String): String =
        engine()?.let(action) ?: "Catlas inactive. Check config.yml and run /catlas reload."

    override fun onCommand(sender: CommandSender, command: Command, label: String, args: Array<out String>) =
        execute(args.joinToString(" "), sender::sendMessage)

    internal fun execute(input: String, reply: Reply): Boolean = try {
        dispatcher.execute(normalize(input), reply)
        true
    } catch (_: CommandSyntaxException) {
        false // Bukkit shows the usage from plugin.yml.
    }

    override fun onTabComplete(sender: CommandSender, command: Command, alias: String, args: Array<out String>) =
        suggestions(args.joinToString(" "))

    private fun normalize(input: String) = input.substringBefore(' ').lowercase() + input.dropWhile { it != ' ' }

    internal fun suggestions(raw: String): List<String> {
        val input = normalize(raw)
        val parsed = dispatcher.parse(input) {}
        // Bukkit replaces only the last token, even for multi-word world names.
        val start = input.lastIndexOf(' ') + 1
        return dispatcher.getCompletionSuggestions(parsed).join().list.map { it.apply(input).drop(start) }
    }
}
