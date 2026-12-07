# media3 reflects on renderer/extractor classes; R8 full mode strips them.
-keep class androidx.media3.** { *; }
-keep class ai.netfly.player.** { *; }
-dontwarn androidx.media3.**
