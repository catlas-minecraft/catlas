import java.io.File
import java.net.URI
import java.net.http.*
import java.nio.file.Files
import java.security.MessageDigest
import java.time.Duration
import java.util.zip.ZipFile
import java.util.concurrent.Executors
import kotlinx.serialization.json.*

// Download concurrently, but keep the number of memory-heavy Minecraft JVMs small.
private val slots = java.util.concurrent.Semaphore(2)
private val client = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(30)).build()
private val cache = File("build/cache").absoluteFile.apply { mkdirs() }
private fun JsonObject.str(key: String) = getValue(key).jsonPrimitive.content

private fun fetch(url: String, file: File, hash: String? = null): File {
    fun valid(f: File) = f.exists() && (hash == null ||
        MessageDigest.getInstance("SHA-1").digest(f.readBytes()).toHexString() == hash)
    if (file.length() > 0 && valid(file)) return file
    val request = HttpRequest.newBuilder(URI.create(url)).timeout(Duration.ofMinutes(15)).GET().build()
    val tmp = File(file.path + ".part")
    repeat(3) {
        try {
            val response = client.send(request, HttpResponse.BodyHandlers.ofFile(tmp.toPath()))
            check(response.statusCode() == 200 && valid(tmp)) { "Bad response for $url: ${response.statusCode()}" }
            check(tmp.renameTo(file))
            return file
        } catch (e: Exception) {
            if (it == 2 || e is InterruptedException) throw e
            Thread.sleep(1000L shl it)
        }
    }
    error(url)
}

private fun extract(meta: JsonObject): Pair<Int, File> {
    val id = meta.str("id")
    val info = fetch(meta.str("url"), File(cache, "$id.json"), meta.str("sha1"))
    val downloads = Json.parseToJsonElement(info.readText()).jsonObject.getValue("downloads").jsonObject
    val out = File(cache, "$id.tsv")
    val version = File(cache, "$id.version")
    if (out.exists() && version.exists()) return version.readText().toInt() to out
    fun download(key: String, file: File) {
        val data = downloads.getValue(key).jsonObject
        fetch(data.str("url"), file, data.str("sha1"))
    }
    val jar = File(cache, "$id.jar")
    val mappings = File(cache, "$id.txt")
    download("server", jar)
    if ("server_mappings" in downloads) download("server_mappings", mappings)
    val dv = ZipFile(jar).use { zip ->
        Json.parseToJsonElement(zip.getInputStream(zip.getEntry("version.json")).reader().readText()).jsonObject.str("world_version").toInt()
    }
    val dir = Files.createTempDirectory(cache.toPath(), "$id-work-").toFile()
    slots.acquire()
    try {
        val tmp = File(dir, "states")
        println("Extract $id ($dv)")
        val log = File(cache, "$id.log")
        val process = ProcessBuilder(
            System.getProperty("java.home") + "/bin/java", "-Xmx512m", "-XX:ActiveProcessorCount=2",
            "-cp", System.getProperty("java.class.path"), "ExtractKt", jar.path, mappings.path, tmp.path
        ).directory(dir).redirectErrorStream(true).redirectOutput(log).start()
        check(process.waitFor() == 0 && tmp.length() > 0) {
            "Extraction failed for $id: ${log.readText().takeLast(1600)}"
        }
        check(tmp.renameTo(out))
        version.writeText(dv.toString())
        if (cache.usableSpace < 2_500_000_000) {
            jar.delete()
            mappings.delete()
        }
        return dv to out
    } finally {
        dir.deleteRecursively()
        slots.release()
    }
}

fun main(args: Array<String>) {
    val target = File("../../crates/catlas-colors/src/generated.rs")
    val current = if (target.exists()) target.useLines { it.first().substringAfterLast(' ') } else "26.3"
    val end = args[1].ifEmpty { current }
    val manifest = File(cache, "manifest.json")
    if (args[1].isNotEmpty()) manifest.delete()
    fetch("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json", manifest)
    val releases = Json.parseToJsonElement(manifest.readText()).jsonObject.getValue("versions").jsonArray
        .map { it.jsonObject }.filter { it.str("type") == "release" }.reversed()
        .dropWhile { it.str("id") != "1.16" }
    val selected = releases.take(releases.indexOfFirst { it.str("id") == end } + 1)
    require(selected.isNotEmpty() && selected.any { it.str("id") == current }) { "Unknown or older release $end" }
    val results = Executors.newFixedThreadPool(8).use { pool ->
        selected.reversed().map { entry -> pool.submit<Pair<Int, File>> { extract(entry) } }.map { it.get() }.reversed()
    }
    check(results.zipWithNext().all { (a, b) -> a.first < b.first }) { "Unexpected DataVersion order" }
    val output = generate(results)
    if (args.first() == "verify") check(target.readText() == output) { "Stale palette" }
    else target.writeText(output)
}
