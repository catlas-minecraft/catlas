package ngo.tsutori.catlas

import java.nio.file.Path
import java.sql.Connection
import java.sql.ResultSet

internal data class FileStamp(val modifiedNs: Long, val size: Long)
internal data class Version(val tile: Tile, val revision: Long, val uploaded: Long, val empty: Boolean)

// Confined to the coordinator thread. All changes for a rendered frame commit together.
internal class State(path: Path) : AutoCloseable {
    private val db: Connection = org.sqlite.JDBC().connect("jdbc:sqlite:${path.toAbsolutePath()}", java.util.Properties())

    init {
        db.createStatement().use {
            it.execute("PRAGMA journal_mode=WAL")
            it.execute("""CREATE TABLE IF NOT EXISTS chunks(
                world_id TEXT, x INTEGER, z INTEGER, south_heights BLOB CHECK(length(south_heights)=32),
                dirty INTEGER NOT NULL DEFAULT 0, rendered_at INTEGER, PRIMARY KEY(world_id,x,z))""")
            it.execute("""CREATE INDEX IF NOT EXISTS dirty_chunks ON chunks(world_id,z,x) WHERE dirty=1""")
            it.execute("""CREATE TABLE IF NOT EXISTS mca_regions(
                world_id TEXT, x INTEGER, z INTEGER, modified_ns INTEGER NOT NULL,
                size INTEGER NOT NULL, header BLOB NOT NULL CHECK(length(header)=8192),
                PRIMARY KEY(world_id,x,z))""")
            it.execute("""CREATE TABLE IF NOT EXISTS tiles(
                world_id TEXT, zoom INTEGER, x INTEGER, y INTEGER, revision INTEGER NOT NULL,
                uploaded_revision INTEGER NOT NULL DEFAULT 0, empty INTEGER NOT NULL, updated_at INTEGER,
                PRIMARY KEY(world_id,zoom,x,y))""")
            it.execute("""CREATE TABLE IF NOT EXISTS jobs(
                world_id TEXT, zoom INTEGER, x INTEGER, y INTEGER, PRIMARY KEY(world_id,zoom,x,y))""")
        }
    }

    fun transaction(block: () -> Unit) {
        db.autoCommit = false
        try {
            block()
            db.commit()
        } catch (t: Throwable) {
            db.rollback()
            throw t
        } finally {
            db.autoCommit = true
        }
    }

    private fun <T> query(sql: String, vararg args: Any, row: (ResultSet) -> T) =
        db.prepareStatement(sql).use { stmt ->
            args.forEachIndexed { i, v -> stmt.setObject(i + 1, v) }
            stmt.executeQuery().use { rs -> buildList { while (rs.next()) add(row(rs)) } }
        }

    private fun update(sql: String, vararg args: Any) {
        db.prepareStatement(sql).use { stmt ->
            args.forEachIndexed { i, v -> stmt.setObject(i + 1, v) }
            stmt.executeUpdate()
        }
    }

    // Query only lightweight file metadata for the common unchanged case.
    fun stamps(world: String) = query(
        "SELECT x,z,modified_ns,size FROM mca_regions WHERE world_id=?", world
    ) { Tile(17, it.getInt(1), it.getInt(2)) to FileStamp(it.getLong(3), it.getLong(4)) }.toMap()

    fun header(world: String, tile: Tile) = query(
        "SELECT header FROM mca_regions WHERE world_id=? AND x=? AND z=?", world, tile.x, tile.y
    ) { it.getBytes(1) }.firstOrNull()

    fun saveHeader(world: String, tile: Tile, stamp: FileStamp, header: ByteArray) =
        update("""INSERT OR REPLACE INTO mca_regions(world_id,x,z,modified_ns,size,header)
            VALUES(?,?,?,?,?,?)""", world, tile.x, tile.y, stamp.modifiedNs, stamp.size, header)

    fun mark(world: String, p: ChunkPos) = update("""INSERT INTO chunks(world_id,x,z,dirty)
        VALUES(?,?,?,1) ON CONFLICT(world_id,x,z) DO UPDATE SET dirty=1""", world, p.x, p.z)

    fun dirty(world: String) = query(
        "SELECT x,z FROM chunks WHERE world_id=? AND dirty=1 ORDER BY z,x", world
    ) { ChunkPos(it.getInt(1), it.getInt(2)) }

    fun edge(world: String, p: ChunkPos) = query(
        "SELECT south_heights FROM chunks WHERE world_id=? AND x=? AND z=?", world, p.x, p.z
    ) { it.getBytes(1) }.firstOrNull()

    fun saveEdges(world: String, edges: Map<ChunkPos, ByteArray>) {
        db.prepareStatement("""INSERT INTO chunks(world_id,x,z,south_heights,rendered_at)
            VALUES(?,?,?,?,unixepoch()) ON CONFLICT(world_id,x,z) DO UPDATE SET
            south_heights=excluded.south_heights,rendered_at=excluded.rendered_at,
            dirty=0""").use { stmt ->
            for ((p, bytes) in edges) {
                stmt.setString(1, world)
                stmt.setInt(2, p.x)
                stmt.setInt(3, p.z)
                stmt.setBytes(4, bytes)
                stmt.addBatch()
            }
            stmt.executeBatch()
        }
    }

    fun enqueue(world: String, t: Tile) =
        update("INSERT OR IGNORE INTO jobs VALUES(?,?,?,?)", world, t.zoom, t.x, t.y)

    fun jobs(world: String, zoom: Int) =
        query("SELECT x,y FROM jobs WHERE world_id=? AND zoom=? ORDER BY x,y", world, zoom) {
            Tile(zoom, it.getInt(1), it.getInt(2))
        }

    fun cancelFull(world: String) = update("DELETE FROM jobs WHERE world_id=? AND zoom=17", world)

    fun finish(world: String, t: Tile) =
        update("DELETE FROM jobs WHERE world_id=? AND zoom=? AND x=? AND y=?", world, t.zoom, t.x, t.y)

    private fun version(rs: ResultSet) = Version(
        Tile(rs.getInt("zoom"), rs.getInt("x"), rs.getInt("y")),
        rs.getLong("revision"), rs.getLong("uploaded_revision"), rs.getBoolean("empty")
    )

    fun current(world: String, t: Tile) = query(
        "SELECT * FROM tiles WHERE world_id=? AND zoom=? AND x=? AND y=?", world, t.zoom, t.x, t.y,
        row = ::version
    ).firstOrNull()

    fun generated(world: String, t: Tile, revision: Long, empty: Boolean) =
        update("""INSERT INTO tiles(world_id,zoom,x,y,revision,empty,updated_at)
            VALUES(?,?,?,?,?,?,unixepoch()) ON CONFLICT(world_id,zoom,x,y) DO UPDATE SET
            revision=excluded.revision,empty=excluded.empty,updated_at=excluded.updated_at""",
            world, t.zoom, t.x, t.y, revision, if (empty) 1 else 0)

    fun pending(world: String) = query(
        "SELECT * FROM tiles WHERE world_id=? AND revision>uploaded_revision ORDER BY zoom DESC",
        world, row = ::version
    )

    fun uploaded(world: String, v: Version) = update(
        """UPDATE tiles SET uploaded_revision=? WHERE world_id=? AND zoom=? AND x=? AND y=? AND revision=?""",
        v.revision, world, v.tile.zoom, v.tile.x, v.tile.y, v.revision
    )

    override fun close() = db.close()
}
