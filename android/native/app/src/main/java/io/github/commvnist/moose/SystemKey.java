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
 * (web/src/shared/store.ts keeps what was sealed). The desktop app's is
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

        /** Whether `find` is sure where it says there is no key: before Android 12, a Keystore that fails says that too. */
        boolean isSure();
    }

    /** What the app remembers of its key beside the Keystore. */
    interface Notes {
        /** Whether a key was made or found before. */
        boolean made();

        void setMade();

        /** In how many runs in a row the key failed, never having worked since. */
        int failedRuns();

        /** The last run it failed in (`run`), or null. */
        String lastFailedRun();

        void setFailedRuns(int runs, String last);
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

    /** A key that failed in this many runs in a row is told as lost. It is kept all the same. */
    static final int GIVEN_UP = 5;

    private final Keys keys;
    private final Notes notes;
    private final String run;

    /** `run`: this run of the app, the same however often its window opens anew. */
    SystemKey(Keys keys, Notes notes, String run) {
        this.keys = keys;
        this.notes = notes;
        this.run = run;
    }

    /** The key, or null where there surely is none. */
    private SecretKey find() throws GeneralSecurityException {
        SecretKey key = keys.find();
        if (key == null && notes.made() && !keys.isSure()) throw new GeneralSecurityException("the key isn't there now");
        if (key != null && !notes.made()) notes.setMade();
        return key;
    }

    private void worked() {
        if (notes.failedRuns() != 0) notes.setFailedRuns(0, null);
    }

    /**
     * Makes the key where there surely is none, or where Android says that the
     * one there is dead. One that only failed stays: other secrets need it.
     */
    byte[] seal(String origin, byte[] secret) throws Refusal {
        if (secret.length != SECRET) throw new Refusal(REFUSED);
        try {
            SecretKey key = find();
            if (key != null) {
                try {
                    byte[] blob = seal(key, origin, secret);
                    worked();
                    return blob;
                } catch (GeneralSecurityException | ProviderException e) {
                    if (!keys.isDead(e)) throw e;
                }
            }
            key = keys.make();
            notes.setMade();
            byte[] blob = seal(key, origin, secret);
            worked();
            return blob;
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
            SecretKey key = find();
            if (key == null) throw new Refusal(LOST);
            Cipher cipher = cipher();
            cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(8 * TAG, blob, 0, IV));
            cipher.updateAAD(bytes(origin));
            byte[] secret = cipher.doFinal(blob, IV, blob.length - IV);
            worked();
            return secret;
        } catch (AEADBadTagException e) {
            throw new Refusal(LOST);
        } catch (GeneralSecurityException | ProviderException e) {
            if (keys.isDead(e)) throw new Refusal(LOST);
            if (!run.equals(notes.lastFailedRun())) notes.setFailedRuns(notes.failedRuns() + 1, run);
            throw new Refusal(notes.failedRuns() >= GIVEN_UP ? LOST : LATER);
        }
    }

    private static Cipher cipher() throws GeneralSecurityException {
        return Cipher.getInstance("AES/GCM/NoPadding");
    }

    private static byte[] bytes(String text) {
        return text.getBytes(java.nio.charset.StandardCharsets.UTF_8);
    }
}
