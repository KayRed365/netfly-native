# media3 reflects on renderer/extractor classes; R8 full mode strips them.
-keep class androidx.media3.** { *; }
-keep class ai.netfly.player.** { *; }
-dontwarn androidx.media3.**

# CloudStream library-android embarque Mozilla Rhino (moteur JS des plugins
# .cs3) : Rhino référence javax.script.* (API Java SE) ABSENTE d'Android.
# Sans ces règles, R8 échoue : « Missing class javax.script.ScriptEngineFactory
# (referenced from: org.mozilla.javascript.engine.RhinoScriptEngineFactory) »
# (runs CI 49810800439 + 49800746712). Les classes javax.script ne sont
# jamais appelées à l'exécution par les plugins Android : -dontwarn suffit.
-dontwarn javax.script.**
-dontwarn org.mozilla.javascript.**
