import java.net.URLClassLoader

plugins {
    kotlin("jvm") version "2.4.21"
    id("com.gradleup.shadow") version "9.3.2"
}

group = "ngo.tsutori.catlas"
version = "0.1.0"

repositories {
    mavenCentral()
    exclusiveContent {
        forRepository { maven("https://libraries.minecraft.net/") }
        filter { includeModule("com.mojang", "brigadier") }
    }
    maven("https://repo.papermc.io/repository/maven-public/")
}

val paperApi = "io.papermc.paper:paper-api:1.20.1-R0.1-SNAPSHOT"
val modernPaper = providers.gradleProperty("modernPaper").isPresent
dependencies {
    compileOnly(paperApi)
    // Paper supplies Brigadier at runtime.
    compileOnly("com.mojang:brigadier:1.1.8")
    testImplementation("com.mojang:brigadier:1.1.8")
    implementation("net.java.dev.jna:jna:5.17.0")
    implementation("org.xerial:sqlite-jdbc:3.50.3.0")
    implementation("software.amazon.awssdk:s3:2.32.29") {
        exclude(group = "software.amazon.awssdk", module = "netty-nio-client")
        exclude(group = "software.amazon.awssdk", module = "apache-client")
    }
    implementation("software.amazon.awssdk:url-connection-client:2.32.29")
    testImplementation(kotlin("test"))
    testCompileOnly(paperApi)
    testRuntimeOnly(if (modernPaper) "io.papermc.paper:paper-api:26.3.build.277-stable" else paperApi)
    testRuntimeOnly("org.junit.platform:junit-platform-launcher:1.13.4")
}

kotlin { jvmToolchain(17) }

val prebuilt = providers.gradleProperty("prebuilt").isPresent
val nativeBuild = tasks.register<Exec>("nativeBuild") {
    workingDir("..")
    commandLine("cargo", "build", "--locked", "--release", "-p", "catlas-ffi")
    onlyIf { !prebuilt }
}
tasks.processResources {
    dependsOn(nativeBuild)
    filesMatching("plugin.yml") { expand("version" to project.version) }
    if (prebuilt) {
        for (name in listOf("macos-arm64/libcatlas_ffi.dylib", "linux-x86_64/libcatlas_ffi.so")) {
            require(file("natives/$name").isFile) { "Missing natives/$name" }
        }
        from("natives") { into("natives") }
    } else {
        val platform = when (System.getProperty("os.name") to System.getProperty("os.arch")) {
            "Mac OS X" to "aarch64" -> "macos-arm64"
            "Linux" to "amd64", "Linux" to "x86_64" -> "linux-x86_64"
            else -> error("Unsupported native target")
        }
        from("../target/release") {
            include(System.mapLibraryName("catlas_ffi"))
            into("natives/$platform")
        }
    }
}
tasks.shadowJar {
    mergeServiceFiles()
    exclude("META-INF/*.SF", "META-INF/*.RSA", "META-INF/*.DSA")
}
// Paper needs the runtime dependencies even when the requested task is "jar".
tasks.jar {
    enabled = false
    dependsOn(tasks.shadowJar)
}
tasks.assemble { dependsOn(tasks.shadowJar) }

val verifyPluginJar = tasks.register("verifyPluginJar") {
    val pluginJar = tasks.shadowJar.flatMap { it.archiveFile }
    inputs.file(pluginJar)
    doLast {
        // Isolate the plugin from Gradle's Kotlin runtime and the test classpath.
        val url = pluginJar.get().asFile.toURI().toURL()
        URLClassLoader(arrayOf(url), ClassLoader.getPlatformClassLoader()).use { loader ->
            loader.loadClass("kotlin.jvm.internal.Intrinsics")
            loader.loadClass("com.sun.jna.NativeLibrary")
            loader.loadClass("org.sqlite.JDBC")
            loader.loadClass("software.amazon.awssdk.services.s3.S3Client")
        }
    }
}
tasks.check { dependsOn(verifyPluginJar) }
if (modernPaper) {
    configurations.testRuntimeClasspath {
        attributes.attribute(TargetJvmVersion.TARGET_JVM_VERSION_ATTRIBUTE, 25)
    }
    tasks.test {
        javaLauncher = javaToolchains.launcherFor { languageVersion = JavaLanguageVersion.of(25) }
    }
}
tasks.test {
    useJUnitPlatform()
    systemProperty("aws.accessKeyId", "local-test")
    systemProperty("aws.secretAccessKey", "local-test")
    jvmArgs("--enable-native-access=ALL-UNNAMED")
}
