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
    // CloudStream extension builds consume the public API from JitPack.
    maven("https://jitpack.io")
}

application {
    mainClass = "ai.netfly.bridge.NetflyBridge"
}

// The official CloudStream `library` module (MainAPI, APIHolder, app/NiceHttp,
// parsed<T>, extractors, response models) replaces our hand-written mocks.
// Exception: com.lagradost.cloudstream3.plugins.Plugin lives in the Android
// *app* module upstream (it takes an android.content.Context), not in
// `library`, so that single class stays mocked on desktop.
sourceSets {
    main {
        java {
            exclude { el ->
                val p = el.path.replace('\\', '/')
                p.startsWith("ai/netfly/bridge/mock/com/lagradost/") &&
                    !p.endsWith("ai/netfly/bridge/mock/com/lagradost/cloudstream3/plugins/Plugin.java") &&
                    !el.isDirectory
            }
        }
    }
}

dependencies {
    // dex2jvm fat-jar is built from kksimp/dex2jvm sources by
    // scripts/build_jvm_bridge.sh and copied to libs/dex2jvm.jar.
    implementation(files("libs/dex2jvm.jar"))

    // Official CloudStream extension API surface (JVM target of `library`).
    implementation("com.github.recloudstream:cloudstream:pre-release")

    // JSON parsing for the stdio protocol.
    implementation("com.google.code.gson:gson:2.11.0")

    // CloudStream plugins call response.document / response.parsed (Jsoup).
    implementation("org.jsoup:jsoup:1.18.1")

    // Real Kotlin runtime and coroutines (pure JVM, no Android dependency).
    implementation("org.jetbrains.kotlin:kotlin-stdlib:2.0.21")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
}

// Print exactly what Gradle resolved for CloudStream, so CI shows whether the
// JitPack artifact is a real JVM jar or an Android stub.
tasks.register("printCloudstreamArtifacts") {
    doLast {
        configurations.runtimeClasspath.get().resolvedConfiguration.resolvedArtifacts
            .filter { it.moduleVersion.id.group.contains("cloudstream") || it.moduleVersion.id.group.contains("lagradost") }
            .forEach { println("CS-ARTIFACT ${it.moduleVersion.id} -> ${it.file.name} (${it.file.length()} bytes)") }
    }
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
