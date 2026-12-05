package android.util;

/** Routes android.util.Log calls to stderr so they appear in the bridge process's logs. */
public class Log {
    public static int d(String tag, String msg) { System.err.println("D/" + tag + ": " + msg); return 0; }
    public static int i(String tag, String msg) { System.err.println("I/" + tag + ": " + msg); return 0; }
    public static int w(String tag, String msg) { System.err.println("W/" + tag + ": " + msg); return 0; }
    public static int e(String tag, String msg) { System.err.println("E/" + tag + ": " + msg); return 0; }
    public static int e(String tag, String msg, Throwable tr) {
        System.err.println("E/" + tag + ": " + msg + " -- " + tr);
        return 0;
    }
    public static int v(String tag, String msg) { System.err.println("V/" + tag + ": " + msg); return 0; }
    public static boolean isLoggable(String tag, int level) { return true; }
    public static final int VERBOSE = 2, DEBUG = 3, INFO = 4, WARN = 5, ERROR = 6, ASSERT = 7;
}
