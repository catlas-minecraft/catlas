package ngo.tsutori.catlas

import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.util.concurrent.ConcurrentLinkedQueue
import kotlin.test.*

class StorageTest {
    @Test fun worldConfig() {
        assertEquals(java.io.File("../fixtures/world.json").readText().trim(), TileFormat.GIF.config(8))
        assertTrue(TileFormat.PNG.config(17).contains("{y}.png"))
    }

    @Test fun signedPathStyleRequests() {
        val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val requests = ConcurrentLinkedQueue<String>()
        val objectBytes = byteArrayOf(1, 2, 3)
        server.createContext("/bucket/tiles/world/17/-1/0.png") { exchange ->
            exchange.use {
                if (it.requestHeaders.getFirst("Authorization")?.startsWith("AWS4-HMAC-SHA256") != true) {
                    it.sendResponseHeaders(403, -1)
                    return@use
                }
                requests.add(it.requestMethod)
                when (it.requestMethod) {
                    "GET" -> if (requests.size == 1) it.sendResponseHeaders(404, -1) else {
                        it.sendResponseHeaders(200, objectBytes.size.toLong())
                        it.responseBody.write(objectBytes)
                    }
                    "PUT" -> {
                        val valid = it.requestHeaders.getFirst("Content-Type") == "image/png" &&
                            objectBytes.contentEquals(it.requestBody.readAllBytes())
                        it.sendResponseHeaders(if (valid) 200 else 400, -1)
                    }
                    "DELETE" -> it.sendResponseHeaders(204, -1)
                }
            }
        }
        server.createContext("/bucket/tiles/world/world.json") { exchange ->
            exchange.use {
                val valid = it.requestMethod == "PUT" &&
                    it.requestHeaders.getFirst("Content-Type") == "application/json" &&
                    it.requestHeaders.getFirst("Cache-Control") == "no-cache" &&
                    it.requestBody.readAllBytes().decodeToString() == TileFormat.PNG.config(12)
                it.sendResponseHeaders(if (valid) 200 else 400, -1)
            }
        }
        server.start()
        try {
            val key = "tiles/world/17/-1/0.png"
            S3("http://127.0.0.1:${server.address.port}", "us-east-1", "bucket", true).use {
                it.publish("tiles/world/world.json", TileFormat.PNG.config(12).toByteArray())
                assertNull(it.get(key))
                it.publish(key, objectBytes)
                assertContentEquals(objectBytes, it.get(key))
                it.publish(key, byteArrayOf())
            }
            assertEquals(listOf("GET", "PUT", "GET", "DELETE"), requests.toList())
        } finally { server.stop(0) }
    }
}
