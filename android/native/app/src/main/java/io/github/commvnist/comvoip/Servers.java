package io.github.commvnist.comvoip;

import android.content.Context;
import android.content.SharedPreferences;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;

/**
 * The servers the app finished a link on, latest first: each holds an
 * account of this person's. The latest opens at start.
 */
final class Servers {
    private static final String KEY = "servers";
    private final SharedPreferences prefs;
    private List<String> list;

    Servers(Context context) {
        prefs = context.getSharedPreferences("comvoip", Context.MODE_PRIVATE);
        list = load(prefs.getString(KEY, "[]"));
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
            android.util.Log.e("Hemstow", "the saved servers can't be read; starting without them", e);
        }
        return out;
    }

    synchronized List<String> list() {
        return new ArrayList<>(list);
    }

    synchronized void remember(String origin) {
        if (!list.isEmpty() && list.get(0).equals(origin)) return;
        List<String> next = new ArrayList<>();
        next.add(origin);
        for (String o : list) if (!o.equals(origin)) next.add(o);
        list = next;
        prefs.edit().putString(KEY, new JSONArray(next).toString()).apply();
    }
}
