package ngo.tsutori.catlas

import software.amazon.awssdk.core.sync.RequestBody
import software.amazon.awssdk.http.urlconnection.UrlConnectionHttpClient
import software.amazon.awssdk.regions.Region
import software.amazon.awssdk.services.s3.S3Client
import software.amazon.awssdk.services.s3.model.S3Exception
import java.net.URI
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption.*
import java.time.Duration

internal interface Storage : AutoCloseable {
    fun get(key: String): ByteArray?
    fun publish(key: String, png: ByteArray)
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

    override fun publish(key: String, png: ByteArray) {
        if (png.isEmpty()) {
            client.deleteObject { it.bucket(bucket).key(key) }
        } else {
            client.putObject({ it.bucket(bucket).key(key).contentType("image/png") }, RequestBody.fromBytes(png))
        }
    }

    override fun close() = client.close()
}

internal class Cache(private val root: Path, private val storage: Storage, private val prefix: String) {
    private fun path(t: Tile, revision: Long) = root.resolve("${t.key}.$revision")
    private fun key(t: Tile) = "$prefix/${t.key}"

    fun read(t: Tile, v: Version?): ByteArray {
        if (v?.empty == true) return byteArrayOf()
        if (v != null) {
            val local = path(t, v.revision)
            if (Files.exists(local)) return Files.readAllBytes(local)
            check(v.uploaded == v.revision) { "Unpublished tile missing: $t. Run a full render." }
        }
        val bytes = storage.get(key(t))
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
    fun publish(v: Version) = storage.publish(key(v.tile), read(v.tile, v))
}
