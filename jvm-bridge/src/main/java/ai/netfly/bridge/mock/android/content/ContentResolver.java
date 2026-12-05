package android.content;

/** Minimal ContentResolver stub. */
public class ContentResolver {
    public static final int SCHEME_FILE    = 0;
    public static final int SCHEME_CONTENT = 1;

    public android.database.Cursor query(
            android.net.Uri uri, String[] projection,
            String selection, String[] args, String order) {
        return null;
    }
}
