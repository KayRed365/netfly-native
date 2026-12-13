plugins {
    id("com.android.library")
    // Version EXPLICITE : AGP 9.5.2 tire transitivement kotlin-gradle-plugin
    // 2.2.10 (runtime) et c'est CETTE instance qui compile les sources Kotlin
    // du plugin, malgre le classpath root force a 2.4.0 (metadata 2.4.0 de
    // library-android illisible par le compilateur 2.2.x, runs CI
    // 49065412407 / 49069117419). Le pinned 2.4.0 court-circuite AGP.
    id("org.jetbrains.kotlin.android") version "2.4.0"
}

android {
    namespace = "ai.netfly.player"
    // library-android (CloudStream) exige compileSdk >= 37 (checkReleaseAarMetadata,
    // run CI 49051255626 : ':tauri-plugin-netflyplayer is currently compiled
    // against android-36'). Le template Tauri 2.13 génère déjà compileSdk = 37.
    compileSdk = 37

    defaultConfig {
        minSdk = 24
        consumerProguardFiles("proguard-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// DSL compilerOptions (kotlinOptions est une erreur de script avec KGP >= 2.4,
// requis par library-android — métadonnées Kotlin 2.4).
kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation(project(":tauri-android"))

    // Moteur de plugins .cs3 (CloudStream) : library-android publie les
    // com.lagradost.cloudstream3.* compilés pour Android (DEX), avec la MÊME
    // ABI que celle contre laquelle les dépôts CloudStream construisent leurs
    // plugins. Version alignée sur library-jvm du pont desktop
    // (scripts/build_jvm_bridge.sh). Le dépôt JitPack est injecté dans
    // gen/android/build.gradle.kts par build-apk.yml (étape gradle patch).
    implementation("com.github.recloudstream.cloudstream:library-android:master-5024ace292-1")

    // media3: the only Android stack that can merge a video source and a
    // separate audio source at playback time without re-encoding.
    val media3 = "1.4.1"
    implementation("androidx.media3:media3-exoplayer:$media3")
    implementation("androidx.media3:media3-exoplayer-hls:$media3")
    implementation("androidx.media3:media3-ui:$media3")
    implementation("androidx.media3:media3-datasource-okhttp:$media3")
}
