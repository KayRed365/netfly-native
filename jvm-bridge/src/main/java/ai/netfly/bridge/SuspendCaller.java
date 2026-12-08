package ai.netfly.bridge;

import kotlin.coroutines.Continuation;
import kotlin.coroutines.CoroutineContext;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlinx.coroutines.BuildersKt;
import kotlinx.coroutines.CoroutineScope;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.Arrays;

/**
 * Calls a Kotlin {@code suspend} function from plain Java.
 *
 * <p>A CloudStream provider declares {@code suspend fun search(query: String)}.
 * The Kotlin compiler turns that into a JVM method whose last parameter is a
 * {@link Continuation} and whose return value is either the result or the
 * COROUTINE_SUSPENDED sentinel. Invoking it directly by reflection therefore
 * usually yields that sentinel instead of the real value.
 *
 * <p>We go through {@code kotlinx.coroutines.BuildersKt.runBlocking}, which
 * drives the coroutine to completion on the calling thread and hands back the
 * actual result. That is exactly what CloudStream's Android host does, minus
 * the Android dispatcher.
 */
final class SuspendCaller {

    private SuspendCaller() {}

    /** True when {@code m} is a Kotlin suspend function. */
    static boolean isSuspend(Method m) {
        Class<?>[] p = m.getParameterTypes();
        return p.length > 0 && Continuation.class.isAssignableFrom(p[p.length - 1]);
    }

    /**
     * Finds a method by name whose non-continuation parameter count matches
     * {@code args.length}. Suspend and plain methods are both accepted; the
     * suspend ones are preferred because CloudStream declares them that way.
     */
    static Method find(Class<?> cls, String name, int argCount) {
        Method plain = null;
        for (Method m : allMethods(cls)) {
            if (!m.getName().equals(name)) continue;
            int params = m.getParameterCount();
            if (isSuspend(m)) {
                if (params - 1 == argCount) return m;
            } else if (params == argCount && plain == null) {
                plain = m;
            }
        }
        return plain;
    }

    private static Method[] allMethods(Class<?> cls) {
        java.util.List<Method> out = new java.util.ArrayList<>();
        Class<?> c = cls;
        while (c != null && c != Object.class) {
            out.addAll(Arrays.asList(c.getDeclaredMethods()));
            c = c.getSuperclass();
        }
        return out.toArray(new Method[0]);
    }

    /**
     * Invokes {@code method} on {@code target}. Suspend methods are driven by
     * runBlocking; plain methods are called directly.
     */
    static Object call(Object target, Method method, Object... args) throws Throwable {
        method.setAccessible(true);

        if (!isSuspend(method)) {
            try {
                return method.invoke(target, args);
            } catch (InvocationTargetException e) {
                throw e.getCause() != null ? e.getCause() : e;
            }
        }

        // runBlocking { method(args..., continuation) }
        return BuildersKt.runBlocking(
                (CoroutineContext) EmptyCoroutineContext.INSTANCE,
                (CoroutineScope scope, Continuation<? super Object> cont) -> {
                    Object[] full = Arrays.copyOf(args, args.length + 1);
                    full[args.length] = cont;
                    try {
                        return method.invoke(target, full);
                    } catch (InvocationTargetException e) {
                        Throwable cause = e.getCause() != null ? e.getCause() : e;
                        if (cause instanceof RuntimeException re) throw re;
                        if (cause instanceof Error err) throw err;
                        throw new RuntimeException(cause);
                    } catch (IllegalAccessException e) {
                        throw new RuntimeException(e);
                    }
                });
    }
}
