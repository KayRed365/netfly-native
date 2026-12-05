package android.os;

import java.util.concurrent.Executor;
import java.util.concurrent.Executors;

/**
 * Minimal Handler mock. CloudStream uses Handler to post work to the
 * main thread; in the bridge we just run the Runnable immediately on the
 * calling thread, which is correct for a synchronous plugin invocation.
 */
public class Handler {
    private static final Executor POOL = Executors.newCachedThreadPool(r -> {
        Thread t = new Thread(r, "android-handler-pool");
        t.setDaemon(true);
        return t;
    });

    public Handler() {}
    public Handler(Looper looper) {}

    public boolean post(Runnable r) { r.run(); return true; }
    public boolean postDelayed(Runnable r, long delayMillis) { r.run(); return true; }
    public void sendEmptyMessage(int what) {}
    public final boolean sendMessage(Message msg) { return true; }
}
