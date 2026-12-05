package android.os;

/** Minimal android.os.Message stub. */
public class Message {
    public int what;
    public int arg1;
    public int arg2;
    public Object obj;

    public static Message obtain() { return new Message(); }
}
