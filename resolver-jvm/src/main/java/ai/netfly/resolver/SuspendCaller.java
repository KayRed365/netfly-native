package ai.netfly.resolver;

import kotlin.coroutines.Continuation;
import kotlin.coroutines.CoroutineContext;
import kotlin.coroutines.EmptyCoroutineContext;
import kotlinx.coroutines.BuildersKt;
import kotlinx.coroutines.CoroutineScope;

import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.util.Arrays;

/**
 * Appelle une fonction Kotlin {@code suspend} depuis Java pur.
 * Adapté du pont JVM netfly-native (SuspendCaller.java, même contrat).
 */
public final class SuspendCaller {

    private SuspendCaller() {}

    /** Vrai si {@code m} est une fonction Kotlin suspend. */
    static boolean isSuspend(Method m) {
        Class<?>[] p = m.getParameterTypes();
        return p.length > 0 && Continuation.class.isAssignableFrom(p[p.length - 1]);
    }

    /** Trouve une méthode par nom dont le nombre de paramètres hors continuation vaut {@code argCount}. */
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

    /** Invoque {@code method} ; les suspend passent par runBlocking. */
    static Object call(Object target, Method method, Object... args) throws Throwable {
        method.setAccessible(true);
        if (!isSuspend(method)) {
            try {
                return method.invoke(target, args);
            } catch (InvocationTargetException e) {
                throw e.getCause() != null ? e.getCause() : e;
            }
        }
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
