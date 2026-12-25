package io.github.commvnist.moose;

import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import android.hardware.biometrics.BiometricManager;
import android.hardware.biometrics.BiometricPrompt;
import android.net.Uri;
import android.os.Build;
import android.os.CancellationSignal;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;
import androidx.annotation.RequiresApi;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.InvalidAlgorithmParameterException;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.ProviderException;
import java.security.SecureRandom;
import java.util.Arrays;
import java.util.Collections;
import java.util.function.Consumer;
import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Android's side of FingerBridge. For each server there is a key in the
 * Android Keystore that works only once for each finger or face shown, of the
 * strong kind, and that Android destroys when another one is added to the
 * phone or all are removed. The question for the finger carries the very
 * operation of that key, so an answer that is made up opens nothing.
 */
final class FingerPhone implements FingerBridge.Phone {
    private static final String STORE = "AndroidKeyStore";
    private static final String ALIAS = "moose-finger-";
    private static final int SECRET = 32;
    /** What tells one key of a server from the next, before the rest of what is sealed. */
    private static final int KEY = 8;
    private static final int IV = 12;
    private static final int TAG = 16;

    private final Activity activity;
    /** The question that is open. On the main thread, as all of this. */
    private CancellationSignal asking;

    FingerPhone(Activity activity) {
        this.activity = activity;
    }

    @Override
    public String state() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return "no";
        return state(activity);
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private static String state(Context context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            int can = context.getSystemService(BiometricManager.class).canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG);
            return can == BiometricManager.BIOMETRIC_SUCCESS ? "yes" : can == BiometricManager.BIOMETRIC_ERROR_NONE_ENROLLED ? "enrol" : "no";
        }
        // Before Android 11 it doesn't say how strong a face is: fingers only,
        // and whether there is one shows in that such a key can be made.
        if (!context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_FINGERPRINT)) return "no";
        try {
            key(ALIAS + "try");
            KeyStore store = KeyStore.getInstance(STORE);
            store.load(null);
            store.deleteEntry(ALIAS + "try");
            return "yes";
        } catch (InvalidAlgorithmParameterException e) {
            return "enrol";
        } catch (GeneralSecurityException | IOException | ProviderException e) {
            return "no";
        }
    }

    @Override
    public void make(String origin, Consumer<FingerBridge.Answer> done) {
        if (!state().equals("yes") || Build.VERSION.SDK_INT < Build.VERSION_CODES.P) {
            done.accept(FingerBridge.Answer.failed(FingerBridge.REFUSED));
            return;
        }
        byte[] id = new byte[KEY];
        byte[] secret = new byte[SECRET];
        SecureRandom random = new SecureRandom();
        random.nextBytes(id);
        random.nextBytes(secret);
        try {
            off(origin);
            Cipher cipher = cipher();
            cipher.init(Cipher.ENCRYPT_MODE, key(alias(origin, id)));
            ask(cipher, origin, true, done, () -> {
                byte[] iv = cipher.getIV();
                if (iv.length != IV) throw new GeneralSecurityException("an IV of " + iv.length + " bytes");
                cipher.updateAAD(bytes(origin));
                byte[] sealed = cipher.doFinal(secret);
                byte[] all = Arrays.copyOf(id, KEY + IV + sealed.length);
                System.arraycopy(iv, 0, all, KEY, IV);
                System.arraycopy(sealed, 0, all, KEY + IV, sealed.length);
                return new FingerBridge.Answer(secret, all, null);
            });
        } catch (GeneralSecurityException | ProviderException e) {
            done.accept(FingerBridge.Answer.failed(FingerBridge.LATER));
        }
    }

    @Override
    public void open(String origin, byte[] sealed, Consumer<FingerBridge.Answer> done) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P || sealed.length != KEY + IV + SECRET + TAG) {
            done.accept(FingerBridge.Answer.failed(FingerBridge.CHANGED));
            return;
        }
        try {
            SecretKey key = (SecretKey) store().getKey(alias(origin, Arrays.copyOf(sealed, KEY)), null);
            if (key == null) {
                done.accept(FingerBridge.Answer.failed(FingerBridge.CHANGED));
                return;
            }
            Cipher cipher = cipher();
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(8 * TAG, sealed, KEY, IV));
            ask(cipher, origin, false, done, () -> {
                cipher.updateAAD(bytes(origin));
                return new FingerBridge.Answer(cipher.doFinal(sealed, KEY + IV, SECRET + TAG), null, null);
            });
        } catch (GeneralSecurityException | ProviderException e) {
            done.accept(FingerBridge.Answer.failed(why(e)));
        }
    }

    @Override
    public void off(String origin) {
        try {
            KeyStore store = store();
            String mine = alias(origin, new byte[0]);
            for (String alias : Collections.list(store.aliases())) if (alias.startsWith(mine)) store.deleteEntry(alias);
        } catch (GeneralSecurityException | ProviderException e) {
            // It opens nothing without what the page threw away.
        }
    }

    private interface Then {
        FingerBridge.Answer get() throws GeneralSecurityException;
    }

    /** Has Android ask for the finger for this one use of `cipher`; `then` uses it. */
    @RequiresApi(Build.VERSION_CODES.P)
    private void ask(Cipher cipher, String origin, boolean first, Consumer<FingerBridge.Answer> done, Then then) {
        if (asking != null) asking.cancel();
        CancellationSignal cancel = asking = new CancellationSignal();
        BiometricPrompt.Builder prompt = new BiometricPrompt.Builder(activity)
                .setTitle(activity.getString(first ? R.string.finger_first : R.string.finger_title))
                .setSubtitle(Uri.parse(origin).getAuthority())
                .setNegativeButton(activity.getString(first ? android.R.string.cancel : R.string.finger_pin), activity.getMainExecutor(), (dialog, which) -> over(cancel, done, FingerBridge.CANCELLED));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) prompt.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG);
        // A face alone would open it for whoever holds the phone up to its owner.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) prompt.setConfirmationRequired(true);
        prompt.build().authenticate(new BiometricPrompt.CryptoObject(cipher), cancel, activity.getMainExecutor(), new BiometricPrompt.AuthenticationCallback() {
            @Override
            public void onAuthenticationSucceeded(BiometricPrompt.AuthenticationResult result) {
                if (asking == cancel) asking = null;
                FingerBridge.Answer answer;
                try {
                    answer = then.get();
                } catch (GeneralSecurityException | ProviderException e) {
                    answer = FingerBridge.Answer.failed(why(e));
                }
                done.accept(answer);
            }

            @Override
            public void onAuthenticationError(int code, CharSequence said) {
                boolean locked = code == BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT || code == BiometricPrompt.BIOMETRIC_ERROR_LOCKOUT_PERMANENT;
                boolean left = code == BiometricPrompt.BIOMETRIC_ERROR_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED || code == BiometricPrompt.BIOMETRIC_ERROR_TIMEOUT;
                over(cancel, done, locked ? FingerBridge.LOCKED : left ? FingerBridge.CANCELLED : FingerBridge.LATER);
            }
        });
    }

    private void over(CancellationSignal cancel, Consumer<FingerBridge.Answer> done, String why) {
        if (asking == cancel) asking = null;
        done.accept(FingerBridge.Answer.failed(why));
    }

    private static String why(Exception e) {
        for (Throwable t = e; t != null; t = t.getCause()) {
            if (t instanceof KeyPermanentlyInvalidatedException || t instanceof AEADBadTagException) return FingerBridge.CHANGED;
        }
        return FingerBridge.LATER;
    }

    private static KeyStore store() throws GeneralSecurityException {
        KeyStore store = KeyStore.getInstance(STORE);
        try {
            store.load(null);
        } catch (IOException e) {
            throw new GeneralSecurityException(e);
        }
        return store;
    }

    private static SecretKey key(String alias) throws GeneralSecurityException {
        KeyGenParameterSpec.Builder spec = new KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setUserAuthenticationRequired(true)
                .setInvalidatedByBiometricEnrollment(true);
        // Before Android 11 this is what it is without being asked for.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) spec.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG);
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE);
        generator.init(spec.build());
        return generator.generateKey();
    }

    private static String alias(String origin, byte[] id) throws GeneralSecurityException {
        byte[] of = MessageDigest.getInstance("SHA-256").digest(bytes(origin));
        return ALIAS + hex(of) + "-" + hex(id);
    }

    private static String hex(byte[] bytes) {
        StringBuilder text = new StringBuilder();
        for (byte each : bytes) text.append(String.format("%02x", each));
        return text.toString();
    }

    private static Cipher cipher() throws GeneralSecurityException {
        return Cipher.getInstance("AES/GCM/NoPadding");
    }

    private static byte[] bytes(String text) {
        return text.getBytes(StandardCharsets.UTF_8);
    }
}
