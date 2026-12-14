package ai.netfly.resolver;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;

import java.util.Map;

/** Gson partagé (sérialisation null incluse pour les réponses HTTP). */
final class GsonHolder {
    static final Gson GSON = new GsonBuilder().serializeNulls().disableHtmlEscaping().create();

    static String json(Object o) {
        return GSON.toJson(o);
    }
}
