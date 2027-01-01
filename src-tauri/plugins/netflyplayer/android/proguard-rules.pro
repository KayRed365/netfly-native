# media3 reflects on renderer/extractor classes; R8 full mode strips them.
-keep class androidx.media3.** { *; }
-keep class ai.netfly.player.** { *; }
-dontwarn androidx.media3.**

# CloudStream plugin ABI is loaded from .cs3 files by DexClassLoader.
# Keep the host-visible base classes and the Android Plugin shim under their
# exact binary names; plugin bytecode links to these names at runtime.
-keep class com.lagradost.cloudstream3.plugins.** { *; }
-keep class com.lagradost.cloudstream3.APIHolder { *; }

# Cs3Host resolves this Kotlin file facade and its top-level extractorApis
# registry by reflection. Preserve both the facade and public static members
# so R8 cannot rename/remove the field used by the family-extractor fallback.
-keep class com.lagradost.cloudstream3.utils.ExtractorApiKt { *; }

# CloudStream library-android embarque Mozilla Rhino (moteur JS des plugins
# .cs3) : Rhino référence javax.script.* (API Java SE) ABSENTE d'Android.
# Sans ces règles, R8 échoue : « Missing class javax.script.ScriptEngineFactory
# (referenced from: org.mozilla.javascript.engine.RhinoScriptEngineFactory) »
# (runs CI 49810800439 + 49800746712). Les classes javax.script ne sont
# jamais appelées à l'exécution par les plugins Android : -dontwarn suffit.
-dontwarn javax.script.**
-dontwarn org.mozilla.javascript.**
