package io.github.commvnist.moose;

import java.math.BigInteger;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.AlgorithmParameters;
import java.security.GeneralSecurityException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.PublicKey;
import java.security.SecureRandom;
import java.security.interfaces.ECPrivateKey;
import java.security.interfaces.ECPublicKey;
import java.security.spec.ECFieldFp;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.ECParameterSpec;
import java.security.spec.ECPoint;
import java.security.spec.ECPrivateKeySpec;
import java.security.spec.ECPublicKeySpec;
import java.util.Arrays;
import java.util.Base64;
import javax.crypto.Cipher;
import javax.crypto.KeyAgreement;
import javax.crypto.Mac;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * What a push is encrypted to on this phone, and how it opens: RFC 8291, the
 * other side of `crypto::encrypt` in crates/server/src/notify/push.rs. All three are
 * base64url, as a browser gives them to a page.
 */
record WebPush(String secret, String p256dh, String auth) {
    private static final int POINT = 65;
    /** Salt, record size, and the length of the sender's key, which follows. */
    private static final int HEADER = 16 + 4 + 1;
    private static final int TAG = 16;
    /** The most a push service takes (RFC 8291, section 4). */
    private static final int LONGEST = 4096;

    static WebPush make() throws GeneralSecurityException {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("EC");
        generator.initialize(new ECGenParameterSpec("secp256r1"));
        KeyPair pair = generator.generateKeyPair();
        ECPoint point = ((ECPublicKey) pair.getPublic()).getW();
        ByteBuffer open = ByteBuffer.allocate(POINT).put((byte) 4).put(wide(point.getAffineX())).put(wide(point.getAffineY()));
        byte[] auth = new byte[16];
        new SecureRandom().nextBytes(auth);
        return new WebPush(text(wide(((ECPrivateKey) pair.getPrivate()).getS())), text(open.array()), text(auth));
    }

    /** What `body` says. Throws for anything not encrypted to these keys. */
    byte[] open(byte[] body) throws GeneralSecurityException {
        if (body == null || body.length < HEADER + POINT + 1 + TAG || body.length > LONGEST || body[HEADER - 1] != POINT) {
            throw new GeneralSecurityException("no push of the one kind there is");
        }
        byte[] salt = Arrays.copyOf(body, 16);
        byte[] sender = Arrays.copyOfRange(body, HEADER, HEADER + POINT);
        int sealed = body.length - HEADER - POINT;
        // One record holds it all.
        if (Integer.toUnsignedLong(ByteBuffer.wrap(body, 16, 4).getInt()) < sealed) throw new GeneralSecurityException("more than one record");

        ECParameterSpec curve = curve();
        KeyFactory keys = KeyFactory.getInstance("EC");
        KeyAgreement agreement = KeyAgreement.getInstance("ECDH");
        agreement.init(keys.generatePrivate(new ECPrivateKeySpec(new BigInteger(1, bytes(secret)), curve)));
        agreement.doPhase(point(keys, curve, sender), true);
        byte[] info = ByteBuffer.allocate(14 + 2 * POINT).put(ascii("WebPush: info\0")).put(bytes(p256dh)).put(sender).array();
        byte[] ikm = hkdf(bytes(auth), agreement.generateSecret(), info, 32);
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE,
                new SecretKeySpec(hkdf(salt, ikm, ascii("Content-Encoding: aes128gcm\0"), 16), "AES"),
                new GCMParameterSpec(TAG * 8, hkdf(salt, ikm, ascii("Content-Encoding: nonce\0"), 12)));
        byte[] padded = cipher.doFinal(body, HEADER + POINT, sealed);
        // The last record ends with a 2, then as many zeros as it likes.
        int end = padded.length - 1;
        while (end >= 0 && padded[end] == 0) end--;
        if (end < 0 || padded[end] != 2) throw new GeneralSecurityException("not the last record");
        return Arrays.copyOf(padded, end);
    }

    private static PublicKey point(KeyFactory keys, ECParameterSpec curve, byte[] open) throws GeneralSecurityException {
        BigInteger x = new BigInteger(1, Arrays.copyOfRange(open, 1, 33));
        BigInteger y = new BigInteger(1, Arrays.copyOfRange(open, 33, POINT));
        BigInteger p = ((ECFieldFp) curve.getCurve().getField()).getP();
        BigInteger right = x.pow(3).add(curve.getCurve().getA().multiply(x)).add(curve.getCurve().getB()).mod(p);
        // Off the curve, a point can draw the secret out bit by bit.
        if (open[0] != 4 || x.compareTo(p) >= 0 || y.compareTo(p) >= 0 || !y.multiply(y).mod(p).equals(right)) {
            throw new GeneralSecurityException("the sender's key is no point of the curve");
        }
        return keys.generatePublic(new ECPublicKeySpec(new ECPoint(x, y), curve));
    }

    static ECParameterSpec curve() throws GeneralSecurityException {
        AlgorithmParameters parameters = AlgorithmParameters.getInstance("EC");
        parameters.init(new ECGenParameterSpec("secp256r1"));
        return parameters.getParameterSpec(ECParameterSpec.class);
    }

    /** HKDF with SHA-256 (RFC 5869), for no more than the one block. */
    static byte[] hkdf(byte[] salt, byte[] key, byte[] info, int length) throws GeneralSecurityException {
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(new SecretKeySpec(salt, "HmacSHA256"));
        mac.init(new SecretKeySpec(mac.doFinal(key), "HmacSHA256"));
        mac.update(info);
        mac.update((byte) 1);
        return Arrays.copyOf(mac.doFinal(), length);
    }

    /** `number` as 32 bytes. */
    private static byte[] wide(BigInteger number) {
        byte[] bytes = number.toByteArray();
        byte[] out = new byte[32];
        int some = Math.min(bytes.length, 32);
        System.arraycopy(bytes, bytes.length - some, out, 32 - some, some);
        return out;
    }

    private static byte[] ascii(String text) {
        return text.getBytes(StandardCharsets.US_ASCII);
    }

    private static String text(byte[] bytes) {
        return Base64.getUrlEncoder().withoutPadding().encodeToString(bytes);
    }

    private static byte[] bytes(String text) {
        return Base64.getUrlDecoder().decode(text);
    }
}
