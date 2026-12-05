package android.database;

/** Minimal Cursor interface stub — plugins rarely use a live cursor during search/extract. */
public interface Cursor {
    boolean moveToFirst();
    boolean moveToNext();
    int getColumnIndex(String name);
    String getString(int column);
    int getInt(int column);
    void close();
}
