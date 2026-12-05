package android.os;

/** Stub Looper. CloudStream's plugin API checks mainLooper() in a few places. */
public class Looper {
    private static final Looper MAIN = new Looper();
    public static Looper getMainLooper() { return MAIN; }
    public static Looper myLooper() { return MAIN; }
    public Thread getThread() { return Thread.currentThread(); }
}
