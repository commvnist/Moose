package io.github.commvnist.moose;

import android.content.Context;
import android.content.SharedPreferences;
import java.util.ArrayList;
import java.util.List;
import java.util.function.BiConsumer;
import org.json.JSONArray;
import org.json.JSONException;

/**
 * The servers whose page said that somebody is signed in, latest first: each
 * holds an account of this person's. The latest opens at start.
 */
final class Servers {
    private static final String KEY = "servers";
    /** The servers taken off the list, whose data stays. */
    private static final String REMOVED = "removed-servers";
    /** Stores the two lists. */
    private final BiConsumer<List<String>, List<String>> saves;
    private List<String> list;
    private List<String> removed;

    Servers(Context context) {
        this(context.getSharedPreferences("moose", Context.MODE_PRIVATE));
    }

    private Servers(SharedPreferences prefs) {
        this(load(prefs.getString(KEY, "[]")), load(prefs.getString(REMOVED, "[]")), (list, removed) ->
            prefs.edit().putString(KEY, new JSONArray(list).toString()).putString(REMOVED, new JSONArray(removed).toString()).apply());
    }

    Servers(List<String> list, List<String> removed, BiConsumer<List<String>, List<String>> saves) {
        this.list = list;
        this.removed = removed;
        this.saves = saves;
    }

    private static List<String> load(String json) {
        List<String> out = new ArrayList<>();
        try {
            JSONArray array = new JSONArray(json);
            for (int i = 0; i < array.length(); i++) {
                String origin = array.optString(i, null);
                if (origin != null && origin.equals(Routes.appOrigin(origin))) out.add(origin);
            }
        } catch (JSONException e) {
            android.util.Log.e("Moose", "the saved servers can't be read; starting without them", e);
        }
        return out;
    }

    synchronized List<String> list() {
        return new ArrayList<>(list);
    }

    /** Whether the app may hold what somebody would miss: also of a server no longer listed. */
    synchronized boolean hold() {
        return !list.isEmpty() || !removed.isEmpty();
    }

    /** Whether somebody signed in at `origin` here, also if it is no longer listed: its notifications still open it. */
    synchronized boolean knows(String origin) {
        return list.contains(origin) || removed.contains(origin);
    }

    /** Takes a server off the list. What the app keeps of it stays. */
    synchronized void forget(String origin) {
        if (!list.contains(origin)) return;
        list = without(list, origin);
        removed = without(removed, origin);
        removed.add(origin);
        saves.accept(list, removed);
    }

    private static List<String> without(List<String> origins, String origin) {
        List<String> out = new ArrayList<>(origins);
        out.remove(origin);
        return out;
    }

    synchronized void remember(String origin) {
        if (!list.isEmpty() && list.get(0).equals(origin)) return;
        list = without(list, origin);
        list.add(0, origin);
        removed = without(removed, origin);
        saves.accept(list, removed);
    }
}
