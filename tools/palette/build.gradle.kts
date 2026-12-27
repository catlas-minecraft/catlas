plugins { kotlin("jvm") version "2.4.21" }
repositories { mavenCentral() }
dependencies { implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.9.0") }
kotlin { jvmToolchain(25) }
for (action in listOf("generate", "verify")) {
    tasks.register<JavaExec>(action) {
        classpath = sourceSets.main.get().runtimeClasspath
        mainClass.set("MainKt")
        args(action, providers.gradleProperty("addVersion").orNull ?: "")
    }
}
