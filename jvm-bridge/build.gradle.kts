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

// Without a repository Gradle cannot resolve Gson/jsoup, and the build dies
// before compiling a single class. dex2jvm itself is a local file (built from
// source in CI by scripts/build_jvm_bridge.sh), so it needs no repository.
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
    // NativeResponse.java imports org.jsoup.*: without this the compile fails
    // with "package org.jsoup does not exist" (seen in the Windows CI log).
    implementation("org.jsoup:jsoup:1.18.1")
}

// Produce a single executable fat-jar so Rust can ship it under resources/jvm-bridge.jar
tasks.jar {
    archiveFileName = "jvm-bridge.jar"
    manifest { attributes["Main-Class"] = "ai.netfly.bridge.NetflyBridge" }
    duplicatesStrategy = DuplicatesStrategy.EXCLUDE
    exclude("META-INF/*.SF", "META-INF/*.DSA", "META-INF/*.RSA")
    from(configurations.runtimeClasspath.get().map { if (it.isDirectory) it else zipTree(it) })
}

tasks.compileJava {
    options.release = 21
    options.encoding = "UTF-8"
}
