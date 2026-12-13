plugins {
    id("com.android.library")
    // Sans version : le classpath root fournit le KGP (force 2.4.0 par
    // l'init script d'android_gradle_patch.py) — même montage que le plugin
    // netflyplayer. Une version explicite ici échoue avec
    // « plugin is already on the classpath with an unknown version ».
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "dev.imal.tauri.androidinstaller"
    // Harmonisé sur 37 (scripts/android_gradle_patch.py remonte toute valeur
    // inférieure) : même exigence compileSdk que library-android.
    compileSdk = 37

    defaultConfig {
        minSdk = 21
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// DSL compilerOptions : l'ancien `kotlinOptions { jvmTarget = "1.8" }` du crate
// crates.io est une ERREUR de script avec KGP >= 2.4
// (« 'var jvmTarget: String' is deprecated. Please migrate to the compilerOptions
// DSL », run CI 49097895416). L'appel est un bloc racine, comme sur netflyplayer.
kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    // androidx.core : FileProvider (androidx.core.content.FileProvider).
    // androidx.appcompat + activity : dépendances transverses du template
    // Tauri, déclarées ici pour l'autonomie du module.
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.appcompat:appcompat:1.7.0")
    implementation("androidx.activity:activity-ktx:1.9.3")
    implementation(project(":tauri-android"))
}
