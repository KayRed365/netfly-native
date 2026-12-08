plugins {
    java
    application
}

// The bridge targets JDK 21 for two reasons:
// 1. dex2jvm requires JDK 21 (documented minimum).
// 2. We load the dex2jvm fat-jar at runtime; it was compiled for version 21.
java {
    toolchain {
        languageVersion = JavaLanguageVersion.of(21)
    }
}

repositories {
    mavenCentral()
}

application {
    mainClass = "ai.netfly.bridge.NetflyBridge"
}

dependencies {
    // dex2jvm fat-jar is built from kksimp/dex2jvm sources by
    // scripts/build_jvm_bridge.sh and copied to libs/dex2jvm.jar.
    implementation(files("libs/dex2jvm.jar"))

    // JSON parsing for the stdio protocol.
    implementation("com.google.code.gson:gson:2.11.0")

    // CloudStream plugins call response.document / response.parsed (Jsoup).
    implementation("org.jsoup:jsoup:1.18.1")

    // A .cs3 is Kotlin bytecode. Its classes reference kotlin.jvm.internal.*,
    // kotlin.Unit, kotlin.coroutines.Continuation and kotlinx.coroutines.*.
    // These are pure-JVM libraries with no Android dependency, so we ship the
    // REAL ones rather than mocking them: a hand-written mock of the coroutine
    // state machine would be wrong in subtle ways and suspend calls would
    // deadlock or return null instead of a value.
    implementation("org.jetbrains.kotlin:kotlin-stdlib:2.0.21")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
}

// Produce a single executable fat-jar so Rust can ship it under resources/jvm-bridge.jar
tasks.jar {
    archiveFileName = "jvm-bridge.jar"
    manifest { attributes["Main-Class"] = "ai.netfly.bridge.NetflyBridge" }
    duplicatesStrategy = DuplicatesStrategy.EXCLUDE
    exclude("META-INF/*.SF", "META-INF/*.DSA", "META-INF/*.RSA", "META-INF/versions/9/module-info.class")
    from(configurations.runtimeClasspath.get().map { if (it.isDirectory) it else zipTree(it) })
}

tasks.compileJava {
    options.release = 21
    options.encoding = "UTF-8"
}
