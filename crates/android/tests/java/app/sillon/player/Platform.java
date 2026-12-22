package app.sillon.player;

import java.util.HashMap;
import java.util.Map;

/** Stands for Platform.kt on the development machine: same methods, kept in memory. */
public final class Platform {
    private final Map<String, byte[]> secrets = new HashMap<>();
    private final StringBuilder journal = new StringBuilder();

    public String filesPath() { return "/data/files"; }

    public String cachePath() { return "/data/cache"; }

    public String languageTag() { return "fr-CA"; }
    public boolean animationsEnabled() { return false; }

    public int utcOffsetSeconds() { return -18000; }

    public boolean openUrl(String url) {
        journal.append("open ").append(url).append('\n');
        return url.startsWith("https://");
    }

    public boolean launchPlayerApp() { return false; }

    public void leave() { throw new IllegalStateException("no activity"); }

    public synchronized boolean saveSecret(String name, byte[] value) {
        secrets.put(name, value.clone());
        return !name.equals("refused");
    }

    public synchronized byte[] loadSecret(String name) { return secrets.get(name); }

    public synchronized boolean deleteSecret(String name) { return secrets.remove(name) != null; }

    public void publishPlayback(String title, String artist, String album, String artworkPath,
            long durationMs, long positionMs, boolean playing, boolean liked) {
        journal.append(String.join("|", title, artist, album, String.valueOf(artworkPath),
                "" + durationMs, "" + positionMs, "" + playing, "" + liked)).append('\n');
    }

    public void endPlayback() { journal.append("end\n"); }

    /** For the test only: what was asked, in order. */
    public String journal() { return journal.toString(); }
}
