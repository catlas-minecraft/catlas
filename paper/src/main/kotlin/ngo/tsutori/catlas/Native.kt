package ngo.tsutori.catlas

import java.io.ByteArrayOutputStream
import com.sun.jna.Memory
import com.sun.jna.NativeLibrary
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.nio.file.Path

internal data class ChunkPos(val x: Int, val z: Int) {
    val region get() = Tile(17, x shr 5, z shr 5)
    val index get() = (z and 31) * 32 + (x and 31)
    val north get() = copy(z = z - 1)
    val south get() = copy(z = z + 1)
}

internal data class Tile(val zoom: Int, val x: Int, val y: Int) {
    val key get() = "$zoom/$x/$y.png"
    val parent get() = Tile(zoom - 1, x shr 1, y shr 1)
    fun children() = List(4) { Tile(zoom + 1, x * 2 + it % 2, y * 2 + it / 2) }
    fun chunk(index: Int) = ChunkPos(x * 32 + index % 32, y * 32 + index / 32)
}

internal class Wire : ByteArrayOutputStream() {
    fun word(value: Int) {
        write(value)
        write(value ushr 8)
    }
    fun blob(value: ByteArray) {
        word(value.size)
        word(value.size ushr 16)
        writeBytes(value)
    }
}

internal data class Patch(val index: Int, val north: ByteArray)
internal data class HeaderDiff(val header: ByteArray, val changed: List<Int>)

internal class Frame(bytes: ByteArray, count: Int) {
    private val edges = bytes.copyOfRange(0, count * 32)
    val png = bytes.copyOfRange(count * 32, bytes.size)
    fun edge(i: Int) = edges.copyOfRange(i * 32, i * 32 + 32)
}

internal class Native(dir: Path) : AutoCloseable {
    private val lib: NativeLibrary
    private val render: com.sun.jna.Function

    init {
        val platform = when (System.getProperty("os.name") to System.getProperty("os.arch")) {
            "Mac OS X" to "aarch64" -> "macos-arm64"
            "Linux" to "amd64", "Linux" to "x86_64" -> "linux-x86_64"
            else -> error("Unsupported platform: ${System.getProperty("os.name")} ${System.getProperty("os.arch")}")
        }
        Files.createDirectories(dir)
        val name = System.mapLibraryName("catlas_ffi")
        val path = dir.resolve(name).toAbsolutePath()
        checkNotNull(javaClass.getResourceAsStream("/natives/$platform/$name")) {
            "Native library missing for $platform"
        }.use { Files.copy(it, path, java.nio.file.StandardCopyOption.REPLACE_EXISTING) }
        lib = NativeLibrary.getInstance(path.toString())
        try {
            check(lib.getFunction("catlas_abi_version").invokeInt(emptyArray()) == 2) { "Incompatible Catlas ABI" }
            render = lib.getFunction("catlas_render")
        } catch (e: Throwable) {
            lib.close()
            throw e
        }
    }

    private fun call(op: Int, wire: Wire, capacity: Int = 2 * 1024 * 1024): ByteArray = Memory(capacity.toLong()).use { output ->
        val input = wire.toByteArray()
        val n = render.invokeInt(arrayOf(op, input, input.size, output, capacity))
        check(n in 0..capacity) {
            val detail = if (n == -3) output.getString(0, "UTF-8") else ""
            detail.ifEmpty { "Catlas native operation $op failed ($n)" }
        }
        output.getByteArray(0, n)
    }

    fun region(path: Path, north: ByteArray): Frame {
        require(north.size == 1024)
        return Frame(call(1, Wire().apply {
            blob(path.toAbsolutePath().toString().toByteArray())
            writeBytes(north)
        }), 1024)
    }

    fun scan(path: Path, previous: ByteArray?): HeaderDiff {
        val bytes = call(4, Wire().apply {
            blob(path.toAbsolutePath().toString().toByteArray())
            blob(previous ?: byteArrayOf())
        }, 8192 + 1024 * 2)
        val indices = ByteBuffer.wrap(bytes, 8192, bytes.size - 8192).order(ByteOrder.LITTLE_ENDIAN)
        return HeaderDiff(bytes.copyOf(8192), List(indices.remaining() / 2) { indices.short.toInt() })
    }

    fun patch(path: Path, png: ByteArray, chunks: List<Patch>) = Frame(call(2, Wire().apply {
        blob(path.toAbsolutePath().toString().toByteArray())
        blob(png)
        word(chunks.size)
        for (chunk in chunks) {
            require(chunk.north.size == 32)
            word(chunk.index)
            writeBytes(chunk.north)
        }
    }), chunks.size)

    fun parent(children: List<ByteArray>) = call(3, Wire().apply { children.forEach { blob(it) } })
    override fun close() = lib.close()
}
