package com.lagradost.api;

/** Desktop mock of CloudStream's multiplatform logger: everything to stderr. */
public final class Log {
    public static void d(String tag, String msg) { System.err.println("D/" + tag + ": " + msg); }
    public static void i(String tag, String msg) { System.err.println("I/" + tag + ": " + msg); }
    public static void w(String tag, String msg) { System.err.println("W/" + tag + ": " + msg); }
    public static void e(String tag, String msg) { System.err.println("E/" + tag + ": " + msg); }
    public static void v(String tag, String msg) { System.err.println("V/" + tag + ": " + msg); }

    private Log() {}
}
