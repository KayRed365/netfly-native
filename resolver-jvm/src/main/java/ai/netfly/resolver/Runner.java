package ai.netfly.resolver;

import java.util.Map;

/**
 * Validation locale : {@code Runner <url> [referer] ...} — extrait chaque URL
 * et imprime le JSON résultat. Aucun secret, aucune dépendance HTTP custom.
 */
public final class Runner {
    public static void main(String[] args) throws Exception {
        if (args.length == 0) {
            System.out.println("usage: Runner <url> [referer] [url] [referer] ...");
            return;
        }
        int size = ExtractorChain.registry().size();
        System.err.println("[runner] registre library-jvm : " + size + " extracteurs");
        if (args[0].equals("list")) {
            for (var api : ExtractorChain.registry()) {
                System.out.println(safeMain(api) + " | " + api.getClass().getSimpleName());
            }
            return;
        }
        if (args[0].equals("candidates")) {            for (int i = 1; i < args.length; i++) {
                String url = args[i];
                System.err.println("[runner] candidats pour " + url + " :");
                for (var api : ExtractorChain.candidatesFor(url)) {
                    System.err.println("  - " + api.getClass().getSimpleName() + " (" + safeMain(api) + ")");
                }
            }
            return;
        }
        for (int i = 0; i < args.length; i++) {
            String url = args[i];
            String referer = i + 1 < args.length && !args[i + 1].startsWith("http") ? args[++i] : "";
            System.err.println("[runner] === " + url);
            Map<String, Object> res = ExtractorChain.extract(url, referer, System.err::println);
            System.out.println(GsonHolder.json(res));
        }
    }

    private static String safeMain(com.lagradost.cloudstream3.utils.ExtractorApi api) {
        try { return String.valueOf(api.getMainUrl()); } catch (Throwable t) { return "?"; }
    }
}
