# media3 reflects on renderer/extractor classes; R8 full mode strips them.
-keep class androidx.media3.** { *; }
-keep class ai.netfly.player.** { *; }

# CloudStream .cs3 plugins are loaded through DexClassLoader and reflection.
# R8 cannot see their runtime references from plugin dex files, so without
# explicit keep rules it strips the app-side Plugin mock and library-android
# APIHolder/BasePlugin classes. On Android 9 this produced:
# ClassNotFoundException: com.lagradost.cloudstream3.plugins.Plugin
# and every CS3 search returned ok=false (observed on a physical SM-G950F).
-keep class com.lagradost.cloudstream3.** { *; }
-keep interface com.lagradost.cloudstream3.** { *; }
-dontwarn androidx.media3.**

# CloudStream library-android embarque Mozilla Rhino (moteur JS des plugins
# .cs3) : Rhino référence javax.script.* (API Java SE) ABSENTE d'Android.
# Sans ces règles, R8 échoue : « Missing class javax.script.ScriptEngineFactory
# (referenced from: org.mozilla.javascript.engine.RhinoScriptEngineFactory) »
# (runs CI 49810800439 + 49800746712). Les classes javax.script ne sont
# jamais appelées à l'exécution par les plugins Android : -dontwarn suffit.
-dontwarn javax.script.**
-dontwarn org.mozilla.javascript.**
