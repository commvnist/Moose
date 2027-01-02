package io.github.commvnist.moose;

import android.content.Context;
import android.content.SharedPreferences;
import java.util.ArrayList;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * The servers whose page said that somebody is signed in, latest first: each
 * holds an account of this person's. The latest opens at start.
 */
final class Servers {
    private static final String KEY = "servers";
    /** The servers taken off the list, whose data stays. */
    private static final String REMOVED = "removed-servers";
    private static final String SIGNED_OUT = "signed-out-servers";
    private static final String NAMES = "server-names";
    /** How much of a community's name is kept: as long as one may be. */
    private static final int NAME_MOST = 100;

    /** Keeps what this holds. */
    interface Store {
        void save(List<String> list, List<String> removed, List<String> signedOut, Map<String, String> names);
    }

    private final Store store;
    private List<String> list;
    private List<String> removed;
    /** Those on the list where nobody is signed in any more: for whoever signs in again, and no longer among the other servers a page shows. */
    private List<String> signedOut;
    /** What the page of each said its community is called. */
    private final Map<String, String> names;

    Servers(Context context) {
        this(context.getSharedPreferences("moose", Context.MODE_PRIVATE));
    }

    private Servers(SharedPreferences prefs) {
        this(load(prefs.getString(KEY, "[]")), load(prefs.getString(REMOVED, "[]")), load(prefs.getString(SIGNED_OUT, "[]")), loadNames(prefs.getString(NAMES, "{}")),
                (list, removed, signedOut, names) -> prefs.edit()
                        .putString(KEY, new JSONArray(list).toString())
                        .putString(REMOVED, new JSONArray(removed).toString())
                        .putString(SIGNED_OUT, new JSONArray(signedOut).toString())
                        .putString(NAMES, new JSONObject(names).toString())
                        .apply());
    }

    Servers(List<String> list, List<String> removed, List<String> signedOut, Map<String, String> names, Store store) {
        this.list = list;
        this.removed = removed;
        this.signedOut = signedOut;
        this.names = new LinkedHashMap<>(names);
        this.store = store;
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

    private static Map<String, String> loadNames(String json) {
        Map<String, String> out = new LinkedHashMap<>();
        try {
            JSONObject names = new JSONObject(json);
            for (Iterator<String> each = names.keys(); each.hasNext(); ) {
                String origin = each.next();
                out.put(origin, names.optString(origin));
            }
        } catch (JSONException e) {
            android.util.Log.e("Moose", "the saved servers' names can't be read; starting without them", e);
        }
        return out;
    }

    private void save() {
        store.save(list, removed, signedOut, names);
    }

    synchronized List<String> list() {
        return new ArrayList<>(list);
    }

    /** Those on the list but `origin` where somebody is signed in. */
    synchronized List<String> others(String origin) {
        List<String> out = without(list, origin);
        out.removeAll(signedOut);
        return out;
    }

    /** What the community of `origin` is called, or "". */
    synchronized String name(String origin) {
        return names.getOrDefault(origin, "");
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
        signedOut = without(signedOut, origin);
        names.remove(origin);
        save();
    }

    private static List<String> without(List<String> origins, String origin) {
        List<String> out = new ArrayList<>(origins);
        out.remove(origin);
        return out;
    }

    synchronized void remember(String origin) {
        boolean anew = signedOut.contains(origin);
        if (!list.isEmpty() && list.get(0).equals(origin) && !anew) return;
        list = without(list, origin);
        list.add(0, origin);
        removed = without(removed, origin);
        signedOut = without(signedOut, origin);
        save();
    }

    /** Nobody is signed in at `origin` any more. */
    synchronized void signedOut(String origin) {
        if (!list.contains(origin) || signedOut.contains(origin)) return;
        signedOut = without(signedOut, origin);
        signedOut.add(origin);
        names.remove(origin);
        save();
    }

    synchronized void called(String origin, String name) {
        if (!list.contains(origin)) return;
        String kept = name.length() > NAME_MOST ? name.substring(0, NAME_MOST) : name;
        if (kept.equals(name(origin))) return;
        if (kept.isEmpty()) names.remove(origin);
        else names.put(origin, kept);
        save();
    }
}
