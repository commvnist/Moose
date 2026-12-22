package io.github.commvnist.moose;

import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyPermanentlyInvalidatedException;
import android.security.keystore.KeyProperties;
import android.security.keystore.StrongBoxUnavailableException;
import androidx.annotation.RequiresApi;
import java.io.IOException;
import java.security.GeneralSecurityException;
import java.security.KeyStore;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;

/**
 * The app's one key in the Android Keystore. It asks for no fingerprint or
 * screen lock: such a key is destroyed when those change.
 */
final class PhoneKeys implements SystemKey.Keys {
    private static final String STORE = "AndroidKeyStore";
    /** Another name is another key, and what this one sealed is lost. */
    private static final String ALIAS = "moose-device-key";

    private final boolean strongBox;

    PhoneKeys(Context context) {
        strongBox = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                && context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE);
    }

    @Override
    public SecretKey find() throws GeneralSecurityException {
        KeyStore store = KeyStore.getInstance(STORE);
        try {
            store.load(null);
        } catch (IOException e) {
            throw new GeneralSecurityException(e);
        }
        return (SecretKey) store.getKey(ALIAS, null);
    }

    @Override
    public SecretKey make() throws GeneralSecurityException {
        if (strongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            SecretKey key = InStrongBox.make();
            if (key != null) return key;
        }
        return make(spec());
    }

    @Override
    public boolean isDead(Exception e) {
        for (Throwable t = e; t != null; t = t.getCause()) {
            if (t instanceof KeyPermanentlyInvalidatedException) return true;
        }
        return false;
    }

    private static KeyGenParameterSpec.Builder spec() {
        return new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE);
    }

    private static SecretKey make(KeyGenParameterSpec.Builder spec) throws GeneralSecurityException {
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE);
        generator.init(spec.build());
        return generator.generateKey();
    }

    /** Apart, since Android 8 lacks what it names. */
    @RequiresApi(Build.VERSION_CODES.P)
    private static final class InStrongBox {
        /** A key in the phone's security chip, or null where it takes none. */
        static SecretKey make() throws GeneralSecurityException {
            try {
                return PhoneKeys.make(spec().setIsStrongBoxBacked(true));
            } catch (StrongBoxUnavailableException e) {
                return null;
            }
        }
    }
}
