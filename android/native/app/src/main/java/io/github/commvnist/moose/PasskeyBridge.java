package io.github.commvnist.moose;

import android.app.Activity;
import android.content.Context;
import android.credentials.CreateCredentialException;
import android.credentials.CreateCredentialRequest;
import android.credentials.CreateCredentialResponse;
import android.credentials.CredentialManager;
import android.credentials.CredentialOption;
import android.credentials.GetCredentialException;
import android.credentials.GetCredentialRequest;
import android.credentials.GetCredentialResponse;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.OutcomeReceiver;
import android.webkit.WebView;
import androidx.annotation.NonNull;
import androidx.annotation.RequiresApi;
import androidx.webkit.JavaScriptReplyProxy;
import androidx.webkit.WebMessageCompat;
import androidx.webkit.WebViewCompat;
import androidx.webkit.WebViewFeature;
import java.nio.charset.StandardCharsets;
import java.util.Base64;
import java.util.HashSet;
import java.util.Set;
import java.util.function.Consumer;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * The page's way to the passkeys on the phone, as `moosePasskey`
 * (web/src/phonePasskey.ts), from Android 14 on: a listener as KeyBridge is,
 * and for the same pages only. "&lt;id&gt; &lt;call&gt; [&lt;base64&gt;]" is
 * answered with JSON of the same id:
 *
 *   state         whether there are any to be had
 *   make options  makes one, from the options a browser would be given, as JSON
 *   use options   signs in with one
 *
 * The passkeys are kept by the app the person chose for them in Android's
 * settings. That app asks the page's server which apps may use its passkeys
 * (crates/server/src/android.rs), and it names releases of this app only. So
 * that no server's page gets at another's, the server asked about is always
 * the one the page is from.
 */
final class PasskeyBridge implements WebViewCompat.WebMessageListener {
    private static final String NAME = "moosePasskey";
    private static final Pattern MESSAGE = Pattern.compile("([A-Za-z0-9-]{1,64}) (state|make|use)(?: ([A-Za-z0-9+/=]{1,65536}))?");

    /** How Android's own calls name what a passkey needs: as Google's library for it does, which is not used here (androidx.credentials, its PublicKeyCredential and the two requests for one). */
    private static final String KEYS = "androidx.credentials.";
    private static final String TYPE = KEYS + "TYPE_PUBLIC_KEY_CREDENTIAL";
    private static final String KIND = KEYS + "BUNDLE_KEY_SUBTYPE";
    private static final String MAKES = KEYS + "BUNDLE_VALUE_SUBTYPE_CREATE_PUBLIC_KEY_CREDENTIAL_REQUEST";
    private static final String USES = KEYS + "BUNDLE_VALUE_SUBTYPE_GET_PUBLIC_KEY_CREDENTIAL_OPTION";
    private static final String OPTIONS = KEYS + "BUNDLE_KEY_REQUEST_JSON";
    private static final String SHOWN = KEYS + "BUNDLE_KEY_REQUEST_DISPLAY_INFO";
    private static final String SHOWN_USER = KEYS + "BUNDLE_KEY_USER_ID";
    private static final String SHOWN_NAME = KEYS + "BUNDLE_KEY_USER_DISPLAY_NAME";
    private static final String MADE = KEYS + "BUNDLE_KEY_REGISTRATION_RESPONSE_JSON";
    private static final String USED = KEYS + "BUNDLE_KEY_AUTHENTICATION_RESPONSE_JSON";

    private final Activity activity;
    private final Set<String> appOrigins;
    private final boolean release;

    PasskeyBridge(Activity activity, Set<String> appOrigins) {
        this.activity = activity;
        this.appOrigins = appOrigins;
        release = Updates.isRelease(activity);
    }

    /** As KeyBridge's. */
    void listen(WebView view) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE || !release) return;
        if (appOrigins.isEmpty() || !WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return;
        WebViewCompat.removeWebMessageListener(view, NAME);
        WebViewCompat.addWebMessageListener(view, NAME, new HashSet<>(appOrigins), this);
    }

    @Override
    public void onPostMessage(
            @NonNull WebView view,
            @NonNull WebMessageCompat message,
            @NonNull Uri sourceOrigin,
            boolean isMainFrame,
            @NonNull JavaScriptReplyProxy reply) {
        if (message.getType() != WebMessageCompat.TYPE_STRING || message.getData() == null) return;
        Matcher asked = MESSAGE.matcher(message.getData());
        if (!asked.matches()) return;
        String origin = KeyBridge.pageOrigin(sourceOrigin.toString(), isMainFrame, view.getUrl(), appOrigins);
        String id = asked.group(1);
        Consumer<String> done = answer -> view.post(() -> {
            // The page may have been left while the person was asked.
            if (origin != null && !origin.equals(Routes.appOrigin(view.getUrl()))) return;
            reply.postMessage("{\"id\":\"" + id + "\"," + answer + "}");
        });
        CredentialManager passkeys = Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE ? null : activity.getSystemService(CredentialManager.class);
        if (asked.group(2).equals("state")) {
            done.accept("\"can\":" + (origin != null && passkeys != null));
            return;
        }
        boolean makes = asked.group(2).equals("make");
        JSONObject options = options(origin, makes, asked.group(3));
        if (options == null || passkeys == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            done.accept(error("refused"));
        } else if (makes) {
            make(activity, passkeys, options, done);
        } else {
            use(activity, passkeys, options, done);
        }
    }

    /**
     * The options of the page at `origin` (null: not the app's own), or null
     * where they name another server than its own. What goes to Android is
     * written anew from what was read here, so both read the same.
     */
    static JSONObject options(String origin, boolean makes, String given) {
        if (origin == null || given == null || !origin.startsWith("https://")) return null;
        String host = Uri.parse(origin).getHost();
        try {
            JSONObject options = new JSONObject(new String(Base64.getDecoder().decode(given), StandardCharsets.UTF_8));
            Object named = makes ? options.getJSONObject("rp").get("id") : options.get("rpId");
            if (host == null || !host.equals(named)) return null;
            if (makes) options.getJSONObject("user").getString("name");
            return options;
        } catch (JSONException | IllegalArgumentException e) {
            return null;
        }
    }

    private static String error(String word) {
        return "\"error\":\"" + word + "\"";
    }

    private static String result(String json) {
        return json == null ? error("failed") : "\"result\":" + JSONObject.quote(json);
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private static void make(Context activity, CredentialManager passkeys, JSONObject options, Consumer<String> done) {
        JSONObject user = options.optJSONObject("user");
        Bundle asked = asked(MAKES, options);
        Bundle data = new Bundle(asked);
        Bundle shown = new Bundle();
        shown.putCharSequence(SHOWN_USER, user.optString("name"));
        shown.putCharSequence(SHOWN_NAME, user.optString("displayName"));
        data.putBundle(SHOWN, shown);
        CreateCredentialRequest request = new CreateCredentialRequest.Builder(TYPE, data, asked).setAlwaysSendAppInfoToProvider(true).build();
        passkeys.createCredential(activity, request, null, activity.getMainExecutor(), new OutcomeReceiver<>() {
            @Override
            public void onResult(CreateCredentialResponse made) {
                done.accept(result(made.getData().getString(MADE)));
            }

            @Override
            public void onError(@NonNull CreateCredentialException e) {
                done.accept(error(CreateCredentialException.TYPE_USER_CANCELED.equals(e.getType()) ? "cancelled"
                        : CreateCredentialException.TYPE_NO_CREATE_OPTIONS.equals(e.getType()) ? "none" : "failed"));
            }
        });
    }

    @RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
    private static void use(Context activity, CredentialManager passkeys, JSONObject options, Consumer<String> done) {
        Bundle asked = asked(USES, options);
        GetCredentialRequest request = new GetCredentialRequest.Builder(new Bundle())
                .addCredentialOption(new CredentialOption.Builder(TYPE, asked, asked).build())
                .build();
        passkeys.getCredential(activity, request, null, activity.getMainExecutor(), new OutcomeReceiver<>() {
            @Override
            public void onResult(GetCredentialResponse used) {
                done.accept(TYPE.equals(used.getCredential().getType()) ? result(used.getCredential().getData().getString(USED)) : error("failed"));
            }

            @Override
            public void onError(@NonNull GetCredentialException e) {
                done.accept(error(GetCredentialException.TYPE_USER_CANCELED.equals(e.getType()) ? "cancelled"
                        : GetCredentialException.TYPE_NO_CREDENTIAL.equals(e.getType()) ? "none" : "failed"));
            }
        });
    }

    private static Bundle asked(String kind, JSONObject options) {
        Bundle bundle = new Bundle();
        bundle.putString(KIND, kind);
        bundle.putString(OPTIONS, options.toString());
        return bundle;
    }
}
