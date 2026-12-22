package io.github.commvnist.moose;

import java.security.GeneralSecurityException;
import java.security.ProviderException;
import java.util.Arrays;
import javax.crypto.AEADBadTagException;
import javax.crypto.Cipher;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * Seals a secret of 32 bytes for one origin under the phone's own key, which
 * never leaves the Android Keystore, and opens it again. Nothing is kept here
 * (web/src/store.ts keeps what was sealed). The desktop app's is
 * desktop/src/keys.js; both answer the same.
 *
 * What is sealed is the 12 bytes the Keystore chose for this one use, then
 * the ciphertext. The origin is part of what the cipher checks.
 */
final class SystemKey {
    /** The key in the Keystore (PhoneKeys), or a test's. */
    interface Keys {
        /** The key, or null where there is none. */
        SecretKey find() throws GeneralSecurityException;

        /** A new key, in place of any before. */
        SecretKey make() throws GeneralSecurityException;

        /** Whether `e` says that the key can never be used again. */
        boolean isDead(Exception e);
    }

    /** Why there is no answer: the words the page knows them by. */
    static final class Refusal extends Exception {
        Refusal(String word) {
            super(word);
        }
    }

    static final String REFUSED = "refused";
    static final String LATER = "later";
    static final String LOST = "lost";

    private static final int SECRET = 32;
    private static final int IV = 12;
    private static final int TAG = 16;
    private static final int MOST = 4096;

    private final Keys keys;

    SystemKey(Keys keys) {
        this.keys = keys;
    }

    /**
     * Makes the key where there is none, or where Android says that the one
     * there is dead. One that only failed stays: other secrets need it.
     */
    byte[] seal(String origin, byte[] secret) throws Refusal {
        if (secret.length != SECRET) throw new Refusal(REFUSED);
        try {
            SecretKey key = keys.find();
            if (key != null) {
                try {
                    return seal(key, origin, secret);
                } catch (GeneralSecurityException | ProviderException e) {
                    if (!keys.isDead(e)) throw e;
                }
            }
            return seal(keys.make(), origin, secret);
        } catch (GeneralSecurityException | ProviderException e) {
            throw new Refusal(LATER);
        }
    }

    private static byte[] seal(SecretKey key, String origin, byte[] secret) throws GeneralSecurityException {
        Cipher cipher = cipher();
        cipher.init(Cipher.ENCRYPT_MODE, key);
        byte[] iv = cipher.getIV();
        if (iv.length != IV) throw new GeneralSecurityException("an IV of " + iv.length + " bytes");
        cipher.updateAAD(bytes(origin));
        byte[] sealed = cipher.doFinal(secret);
        byte[] blob = Arrays.copyOf(iv, IV + sealed.length);
        System.arraycopy(sealed, 0, blob, IV, sealed.length);
        return blob;
    }

    /** Never makes a key: without the one that sealed it, `blob` is lost. */
    byte[] open(String origin, byte[] blob) throws Refusal {
        if (blob.length == 0 || blob.length > MOST) throw new Refusal(REFUSED);
        if (blob.length != IV + SECRET + TAG) throw new Refusal(LOST);
        try {
            SecretKey key = keys.find();
            if (key == null) throw new Refusal(LOST);
            Cipher cipher = cipher();
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(8 * TAG, blob, 0, IV));
            cipher.updateAAD(bytes(origin));
            return cipher.doFinal(blob, IV, blob.length - IV);
        } catch (AEADBadTagException e) {
            throw new Refusal(LOST);
        } catch (GeneralSecurityException | ProviderException e) {
            throw new Refusal(keys.isDead(e) ? LOST : LATER);
        }
    }

    private static Cipher cipher() throws GeneralSecurityException {
        return Cipher.getInstance("AES/GCM/NoPadding");
    }

    private static byte[] bytes(String text) {
        return text.getBytes(java.nio.charset.StandardCharsets.UTF_8);
    }
}
