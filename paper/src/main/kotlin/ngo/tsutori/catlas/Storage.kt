package ngo.tsutori.catlas

import software.amazon.awssdk.core.sync.RequestBody
import software.amazon.awssdk.http.urlconnection.UrlConnectionHttpClient
import software.amazon.awssdk.regions.Region
import software.amazon.awssdk.services.s3.S3Client
import software.amazon.awssdk.services.s3.model.S3Exception
import java.io.ByteArrayOutputStream
import javax.imageio.ImageIO
import java.net.URI
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption.*
import java.time.Duration

internal interface Storage : AutoCloseable {
    fun get(key: String): ByteArray?
    fun publish(key: String, bytes: ByteArray)
}

internal class S3(endpoint: String, region: String, private val bucket: String, pathStyle: Boolean) : Storage {
    private val client = S3Client.builder()
        .httpClientBuilder(UrlConnectionHttpClient.builder())
        .region(Region.of(region))
        .apply { if (endpoint.isNotBlank()) endpointOverride(URI.create(endpoint)) }
        .serviceConfiguration { it.pathStyleAccessEnabled(pathStyle).chunkedEncodingEnabled(false) }
        .requestChecksumCalculation(software.amazon.awssdk.core.checksums.RequestChecksumCalculation.WHEN_REQUIRED)
        .overrideConfiguration { it.apiCallTimeout(Duration.ofSeconds(30)) }
        .build()

    override fun get(key: String): ByteArray? = try {
        client.getObjectAsBytes { it.bucket(bucket).key(key) }.asByteArray()
    } catch (e: S3Exception) {
        if (e.statusCode() == 404) null else throw e
    }

    override fun publish(key: String, bytes: ByteArray) {
        if (bytes.isEmpty()) {
            client.deleteObject { it.bucket(bucket).key(key) }
        } else {
            client.putObject({
                it.bucket(bucket).key(key)
                if (key.endsWith(".json")) it.contentType("application/json").cacheControl("no-cache")
                else it.contentType("image/${key.substringAfterLast('.')}")
            }, RequestBody.fromBytes(bytes))
        }
    }

    override fun close() = client.close()
}

internal enum class TileFormat(val extension: String) {
    GIF("gif"), PNG("png");

    val template get() = "{z}/{x}/{y}.$extension"

    fun config(min: Int) =
        """{"version":1,"tiles":{"path":"$template","size":512,"minZoom":$min,"maxZoom":17}}"""

    companion object {
        fun parse(value: String) = entries.firstOrNull { it.extension.equals(value, ignoreCase = true) }
            ?: error("render.format must be gif or png")
    }

    // Native rendering and local revisions always use lossless PNG.
    fun convert(bytes: ByteArray, destination: TileFormat): ByteArray {
        if (this == destination || bytes.isEmpty()) return bytes
        val image = ImageIO.read(bytes.inputStream()) ?: error("Invalid tile image")
        require(image.width == 512 && image.height == 512) { "Invalid tile dimensions" }
        val output = ByteArrayOutputStream()
        check(ImageIO.write(image, destination.extension, output))
        return output.toByteArray()
    }
}

internal class Cache(
    private val root: Path, private val storage: Storage, private val prefix: String,
    private val format: TileFormat
) {
    private fun path(t: Tile, revision: Long) = root.resolve("${t.key}.$revision")
    private fun key(t: Tile) = "$prefix/" + format.template
        .replace("{z}", t.zoom.toString()).replace("{x}", t.x.toString()).replace("{y}", t.y.toString())

    fun read(t: Tile, v: Version?): ByteArray {
        if (v?.empty == true) return byteArrayOf()
        if (v != null) {
            val local = path(t, v.revision)
            if (Files.exists(local)) return Files.readAllBytes(local)
            check(v.uploaded == v.revision) { "Unpublished tile missing: $t. Run a full render." }
        }
        val bytes = storage.get(key(t))?.let { format.convert(it, TileFormat.PNG) }
        if (v == null) return bytes ?: byteArrayOf()
        checkNotNull(bytes) { "Published tile missing: $t. Run a full render." }
        stage(t, v.revision, bytes)
        return bytes
    }

    // Commit the new file before advancing SQLite's pointer to this revision.
    fun stage(t: Tile, revision: Long, bytes: ByteArray) {
        if (bytes.isEmpty()) return
        val target = path(t, revision)
        Files.createDirectories(target.parent)
        val tmp = target.resolveSibling("${target.fileName}.tmp")
        Files.write(tmp, bytes)
        Files.move(tmp, target, ATOMIC_MOVE, REPLACE_EXISTING)
    }

    fun retire(v: Version) = Files.deleteIfExists(path(v.tile, v.revision))
    fun publish(v: Version) = storage.publish(key(v.tile), TileFormat.PNG.convert(read(v.tile, v), format))
}
