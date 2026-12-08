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
    google()
    maven("https://jitpack.io")

    // library-jvm's published POM is unreliable (upstream's immutable snapshot
    // declares master-SNAPSHOT), so take the jar straight from JitPack and
    // reproduce its dependencies by hand below.
    exclusiveContent {
        forRepository {
            maven {
                name = "pinnedCloudstreamArtifact"
                url = uri("https://jitpack.io")
                metadataSources { artifact() }
            }
        }
        filter { includeModule("com.github.recloudstream.cloudstream", "library-jvm") }
    }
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

// Pin the published pre-release build of the JVM target of `library`.
val cloudstreamVersion = "pre-release"

dependencies {
    // dex2jvm fat-jar is built from kksimp/dex2jvm sources by
    // scripts/build_jvm_bridge.sh and copied to libs/dex2jvm.jar.
    implementation(files("libs/dex2jvm.jar"))

    // Official CloudStream extension API surface (JVM target of `library`).
    implementation("com.github.recloudstream.cloudstream:library-jvm:$cloudstreamVersion@jar")

    // library-jvm declares all of these as `implementation`, so they never reach
    // our compile classpath through transitive resolution. Mirror them exactly;
    // missing any one of them shows up as a NoClassDefFoundError at plugin run
    // time, not at build time.
    implementation("androidx.annotation:annotation-jvm:1.9.1")
    implementation("org.jetbrains.kotlinx:atomicfu:0.26.0")
    implementation("org.jetbrains.kotlinx:kotlinx-datetime:0.6.1")
    implementation("org.jetbrains.kotlinx:kotlinx-io-core:0.6.0")
    implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.7.3")
    implementation("com.fleeksoft.ksoup:ksoup:0.2.2")
    implementation("io.ktor:ktor-http:3.0.3")
    implementation("com.github.Blatzar:NiceHttp:0.4.13")
    implementation("org.mozilla:rhino:1.7.15")
    implementation("dev.whyoleg.cryptography:cryptography-core:0.4.0")
    implementation("dev.whyoleg.cryptography:cryptography-provider-optimal:0.4.0")
    implementation("org.jetbrains.kotlin:kotlin-reflect:2.0.21")
    implementation("com.fasterxml.jackson.module:jackson-module-kotlin:2.13.1")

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
    exclude("META-INF/*.SF", "META-INF/*.DSA", "META-INF/*.RSA", "META-INF/versions/9/module-info.class", "module-info.class")
    from(configurations.runtimeClasspath.get().map { if (it.isDirectory) it else zipTree(it) })
}

tasks.compileJava {
    options.release = 21
    options.encoding = "UTF-8"
}
