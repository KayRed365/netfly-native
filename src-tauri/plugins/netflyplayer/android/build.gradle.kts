plugins {
    id("com.android.library")
    // Sans version : le classpath root fournit le KGP (force 2.4.0 par
    // l'init script) et AGP est monte en 9.6.0-alpha05 (KGP embarque
    // 2.4.20 >= 2.4) — le compilateur lit le metadata 2.4.0 de
    // library-android. Une version explicite ici echoue avec
    // « plugin is already on the classpath with an unknown version ».
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "ai.netfly.player"
    // library-android (CloudStream) exige compileSdk >= 37 (checkReleaseAarMetadata,
    // run CI 49051255626 : ':tauri-plugin-netflyplayer is currently compiled
    // against android-36'). Le template Tauri 2.13 génère déjà compileSdk = 37.
    compileSdk = 37

    defaultConfig {
        minSdk = 24
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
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
    implementation("com.github.recloudstream.cloudstream:library-android:5024ace292")

    // media3: the only Android stack that can merge a video source and a
    // separate audio source at playback time without re-encoding.
    val media3 = "1.4.1"
    implementation("androidx.media3:media3-exoplayer:$media3")
    implementation("androidx.media3:media3-exoplayer-hls:$media3")
    implementation("androidx.media3:media3-ui:$media3")
    implementation("androidx.media3:media3-datasource-okhttp:$media3")
    // PHASE 8.2 (QA 2026-12) : décodeurs LOGICIELS pour les appareils dont le
    // hardware ne couvre tout : AV1 et audio AC3/EAC3/DTS/DTSHD.
    // CORRECTIF CI (16/12, runs 49800746712 + 49800746841) : les artefacts
    // `androidx.media3:media3-exoplayer-av1` et `media3-exoplayer-ffmpeg`
    // N'EXISTENT PAS sur Google Maven (curl 404 sur le group-index, seuls
    // dash/hls/ima/midi/rtsp/smoothstreaming/workmanager sont publiés).
    // Les extensions officielles AV1/FFmpeg de Media3 ne sont JAMAIS publiées
    // (licences ffmpeg) : elles doivent être compilées depuis
    // androidx/media3 extensions/ffmpeg (NDK). Retirées pour rendre le build
    // vert ; le décodage logiciel AV1/DTS reste en TECH_DEBT — sur APK,
    // ExoPlayer passe par les décodeurs HARDWARE de l'appareil (H.264/H.265
    // universels, AV1 sur les appareils récents), le fichier MKV sans codec
    // hardware reste hors lecture sur APK (OK sur EXE via mpv).
}

dependencies {
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test:core:1.6.1")
    androidTestImplementation("androidx.test:core-ktx:1.6.1")
    androidTestImplementation("androidx.test.ext:junit-ktx:1.2.1")
}
