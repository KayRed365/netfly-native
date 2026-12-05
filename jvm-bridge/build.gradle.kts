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

application {
    mainClass = "ai.netfly.bridge.NetflyBridge"
}

dependencies {
    // dex2jvm fat-jar must be built first and placed at libs/dex2jvm.jar
    // (`./build.sh` from kksimp/dex2jvm).
    // The jar has zero external dependencies: it ships everything it needs.
    implementation(files("libs/dex2jvm.jar"))

    // JSON parsing for the stdio protocol. We use a minimal dependency so the
    // fat-jar that GitHub CI bundles stays small (<10 MB before dex2jvm).
    implementation("com.google.code.gson:gson:2.11.0")
}

// Produce a single executable fat-jar so Rust can ship it under resources/jvm-bridge.jar
tasks.jar {
    archiveFileName = "jvm-bridge.jar"
    manifest { attributes["Main-Class"] = "ai.netfly.bridge.NetflyBridge" }
    duplicatesStrategy = DuplicatesStrategy.WARN
    from(configurations.runtimeClasspath.get().map { if (it.isDirectory) it else zipTree(it) })
}

tasks.compileJava {
    options.release = 21
}
