# The FileProvider is referenced only from the merged manifest, so keep R8 from
# stripping it when the host app minifies.
-keep class androidx.core.content.FileProvider { *; }
